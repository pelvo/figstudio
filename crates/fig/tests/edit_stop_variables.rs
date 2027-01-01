//! Gradient stops bound to colour variables (`stopsVar`): bind and unbind, save and reopen, undo,
//! the type and scope checks, and what a value or mode change and a deleted variable do to a
//! bound stop.

use std::path::PathBuf;

use figstudio_fig::edit::{
    EditOp, GradientKind, History, PaintPatch, PaintSlot, PaintSpec, StopSpec, VarScope, VarType,
    VarValue, execute_edit_ops,
};
use figstudio_fig::{Document, Guid, Val};

struct Fx {
    doc: Document,
    h: History,
    page: Guid,
}

impl Fx {
    /// A fixture whose schema defines `Paint.stopsVar` (`corners.fig`, unlike `structure.fig`).
    fn new() -> Fx {
        Fx::open("corners.fig")
    }

    fn open(fixture: &str) -> Fx {
        let doc = Document::open(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(fixture),
        )
        .unwrap();
        let page = doc.pages[0];
        Fx {
            doc,
            h: History::new(50),
            page,
        }
    }

    fn run(&mut self, ops: Vec<EditOp>) -> Result<Vec<Guid>, String> {
        execute_edit_ops(&mut self.doc, &mut self.h, &ops, None, None, false)
            .map(|r| r.0.created_ids)
            .map_err(|e| e.to_string())
    }

    fn data(&self, id: Guid) -> &Val {
        &self.doc.node(id).unwrap().data
    }

    /// A frame with a linear gradient (red to blue) as its first fill.
    fn gradient_frame(&mut self) -> Guid {
        let page = self.page;
        let frame = self
            .run(vec![EditOp::CreateShape {
                id: None,
                kind: "FRAME".into(),
                parent: page,
                name: None,
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 50.0,
                corner_radius: 0.0,
                fill_hex: Some("#FFFFFF".into()),
                count: None,
                star_inner_scale: None,
            }])
            .unwrap()[0];
        self.run(vec![EditOp::AddPaint {
            target: frame,
            slot: PaintSlot::Fill,
            paint: PaintSpec::Gradient {
                kind: GradientKind::Linear,
                stops: vec![
                    StopSpec {
                        position: 0.0,
                        hex: "#FF0000FF".into(),
                        from: None,
                    },
                    StopSpec {
                        position: 1.0,
                        hex: "#0000FFFF".into(),
                        from: None,
                    },
                ],
                from: None,
                to: None,
                opacity: None,
                visible: None,
                blend_mode: None,
            },
            index: Some(0),
        }])
        .unwrap();
        frame
    }

    /// A `Theme` collection with Light (the default) and Dark modes, and its `brand` colour
    /// variable, `#336699` in Light and `#0000FF` in Dark. Returns `(collection, dark, brand)`.
    fn brand(&mut self) -> (Guid, Guid, Guid) {
        let ids = self
            .run(vec![EditOp::CreateVariableCollection {
                name: "Theme".into(),
                modes: vec!["Light".into(), "Dark".into()],
            }])
            .unwrap();
        let (set, dark) = (ids[0], ids[2]);
        let brand = self
            .run(vec![EditOp::CreateVariable {
                collection: set,
                name: "brand".into(),
                kind: VarType::Color,
                value: VarValue::Color("#336699".into()),
            }])
            .unwrap()[0];
        self.run(vec![EditOp::SetVariableValue {
            variable: brand,
            mode: dark,
            value: VarValue::Color("#0000FF".into()),
        }])
        .unwrap();
        (set, dark, brand)
    }
}

/// The first fill of `node`.
fn first_fill(data: &Val) -> &Val {
    &data.get("fillPaints").unwrap().items()[0]
}

/// Stop `k` of the first fill's `stopsVar`.
fn stop_var(data: &Val, k: usize) -> &Val {
    &first_fill(data).get("stopsVar").unwrap().items()[k]
}

/// The colour a stop stores, as `(r, g, b)`.
fn stop_rgb(stop: &Val) -> (f64, f64, f64) {
    let c = stop.get("color").unwrap();
    let ch = |k: &str| f64::from(c.num(k).unwrap());
    (ch("r"), ch("g"), ch("b"))
}

fn assert_rgb(actual: (f64, f64, f64), expected: (f64, f64, f64), what: &str) {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-3;
    assert!(
        close(actual.0, expected.0) && close(actual.1, expected.1) && close(actual.2, expected.2),
        "{what}: {actual:?} != {expected:?}"
    );
}

fn bind_stop(target: Guid, stop_index: usize, variable: Option<Guid>) -> EditOp {
    EditOp::BindStopVariable {
        target,
        field: "fillPaints".into(),
        paint_index: 0,
        stop_index,
        variable,
    }
}

#[test]
fn a_gradient_stop_binds_a_colour_variable_and_survives_save_and_undo() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let (_, _, brand) = f.brand();
    f.run(vec![bind_stop(frame, 1, Some(brand))]).unwrap();

    // The stop stores the variable, and its colour is the variable's Light colour.
    let check = |data: &Val| {
        assert_eq!(
            stop_var(data, 1)
                .path(&["colorVar", "value", "alias", "guid"])
                .and_then(Val::as_guid),
            Some(brand),
            "stop 1 is bound"
        );
        assert!(
            stop_var(data, 0).get("colorVar").is_none(),
            "stop 0 stays unbound"
        );
        assert_rgb(
            stop_rgb(&first_fill(data).get("stops").unwrap().items()[1]),
            (0.2, 0.4, 0.6),
            "the stop's colour",
        );
    };
    check(f.data(frame));

    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    check(&reopened.node(frame).unwrap().data);

    f.h.undo(&mut f.doc).unwrap();
    assert!(
        first_fill(f.data(frame)).get("stopsVar").is_none(),
        "undo removes the binding"
    );
}

#[test]
fn a_bound_stop_follows_its_variable_value_and_the_active_mode() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let (set, dark, brand) = f.brand();
    f.run(vec![bind_stop(frame, 1, Some(brand))]).unwrap();

    f.run(vec![EditOp::SetVariableMode {
        container: frame,
        collection: set,
        mode: Some(dark),
    }])
    .unwrap();
    let stop = &first_fill(f.data(frame)).get("stops").unwrap().items()[1];
    assert_rgb(stop_rgb(stop), (0.0, 0.0, 1.0), "the Dark mode's colour");
    assert_rgb(
        stop_rgb(stop_var(f.data(frame), 1)),
        (0.0, 0.0, 1.0),
        "the stored stopsVar colour follows too",
    );

    f.run(vec![EditOp::SetVariableColor {
        variable: brand,
        mode: dark,
        hex: "#FF0000".into(),
    }])
    .unwrap();
    assert_rgb(
        stop_rgb(&first_fill(f.data(frame)).get("stops").unwrap().items()[1]),
        (1.0, 0.0, 0.0),
        "a value change",
    );

    f.run(vec![bind_stop(frame, 1, None)]).unwrap();
    assert!(
        stop_var(f.data(frame), 1).get("colorVar").is_none(),
        "unbound"
    );
    assert_rgb(
        stop_rgb(&first_fill(f.data(frame)).get("stops").unwrap().items()[1]),
        (1.0, 0.0, 0.0),
        "unbinding keeps the last colour",
    );
}

#[test]
fn a_file_whose_schema_has_no_stop_variable_field_refuses_the_bind() {
    // structure.fig's Paint has no `stopsVar`; writing one would store a field the file cannot read.
    let mut f = Fx::open("structure.fig");
    let frame = f.gradient_frame();
    let (_, _, brand) = f.brand();
    assert!(
        f.run(vec![bind_stop(frame, 1, Some(brand))]).is_err(),
        "no stopsVar field in this file's schema"
    );
    assert!(first_fill(f.data(frame)).get("stopsVar").is_none());
}

#[test]
fn a_gradient_stop_refuses_a_non_colour_variable_a_scope_it_excludes_and_a_missing_stop() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let set = f
        .run(vec![EditOp::CreateVariableCollection {
            name: "Tokens".into(),
            modes: vec![],
        }])
        .unwrap()[0];
    let radius = f
        .run(vec![EditOp::CreateVariable {
            collection: set,
            name: "radius".into(),
            kind: VarType::Number,
            value: VarValue::Number(4.0),
        }])
        .unwrap()[0];
    assert!(
        f.run(vec![bind_stop(frame, 1, Some(radius))]).is_err(),
        "a number variable cannot colour a stop"
    );

    let (_, _, brand) = f.brand();
    f.run(vec![EditOp::SetVariableScopes {
        variable: brand,
        scopes: vec![VarScope::Stroke],
    }])
    .unwrap();
    assert!(
        f.run(vec![bind_stop(frame, 1, Some(brand))]).is_err(),
        "a stroke-only variable on a fill stop"
    );
    assert!(
        f.run(vec![bind_stop(frame, 5, None)]).is_err(),
        "a stop the gradient does not have"
    );
    assert!(
        first_fill(f.data(frame)).get("stopsVar").is_none(),
        "no refused bind writes a stop"
    );
}

#[test]
fn deleting_a_colour_variable_unbinds_its_gradient_stops() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let (_, _, brand) = f.brand();
    f.run(vec![bind_stop(frame, 0, Some(brand))]).unwrap();
    f.run(vec![EditOp::DeleteVariable { variable: brand }])
        .unwrap();
    assert!(
        stop_var(f.data(frame), 0).get("colorVar").is_none(),
        "the deleted variable leaves no alias on the stop"
    );
}

fn stop(position: f64, hex: &str, from: Option<usize>) -> StopSpec {
    StopSpec {
        position,
        hex: hex.into(),
        from,
    }
}

/// Replaces the first fill's stops with `stops`.
fn update_stops(f: &mut Fx, frame: Guid, stops: Vec<StopSpec>) -> Result<Vec<Guid>, String> {
    f.run(vec![EditOp::UpdatePaint {
        target: frame,
        slot: PaintSlot::Fill,
        index: 0,
        patch: PaintPatch {
            stops: Some(stops),
            ..Default::default()
        },
    }])
}

/// Stop `k` of the first fill's `stopsVar` is bound to `variable`.
fn bound_to(data: &Val, k: usize, variable: Guid) -> bool {
    first_fill(data)
        .get("stopsVar")
        .and_then(|v| v.items().get(k))
        .and_then(|entry| entry.path(&["colorVar", "value", "alias", "guid"]))
        .and_then(Val::as_guid)
        == Some(variable)
}

/// Stop `k` of the first fill's `stopsVar` has no binding.
fn unbound(data: &Val, k: usize) -> bool {
    stop_var(data, k).get("colorVar").is_none()
}

/// How many stops of the first fill are bound.
fn bound_count(data: &Val) -> usize {
    first_fill(data)
        .get("stopsVar")
        .map(|v| {
            v.items()
                .iter()
                .filter(|entry| entry.get("colorVar").is_some())
                .count()
        })
        .unwrap_or_default()
}

#[test]
fn inserting_a_stop_leaves_each_binding_on_its_own_stop() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let (_, _, brand) = f.brand();
    f.run(vec![bind_stop(frame, 1, Some(brand))]).unwrap();

    // A stop at 0.5 comes between the two; the blue stop (old index 1) is now index 2.
    update_stops(
        &mut f,
        frame,
        vec![
            stop(0.0, "#FF0000FF", Some(0)),
            stop(0.5, "#00FF00FF", None),
            stop(1.0, "#0000FFFF", Some(1)),
        ],
    )
    .unwrap();

    let check = |data: &Val| {
        let fill = first_fill(data);
        assert_eq!(fill.get("stops").unwrap().items().len(), 3);
        assert_eq!(fill.get("stopsVar").unwrap().items().len(), 3);
        assert!(
            unbound(data, 0) && unbound(data, 1),
            "the new stop and the red stop stay unbound"
        );
        assert!(
            bound_to(data, 2, brand),
            "the binding moved with the blue stop to index 2"
        );
        assert_rgb(
            stop_rgb(&fill.get("stops").unwrap().items()[1]),
            (0.0, 1.0, 0.0),
            "the new stop keeps its own colour",
        );
    };
    check(f.data(frame));

    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    check(&reopened.node(frame).unwrap().data);

    f.h.undo(&mut f.doc).unwrap();
    let data = f.data(frame);
    assert_eq!(first_fill(data).get("stops").unwrap().items().len(), 2);
    assert!(
        bound_to(data, 1, brand),
        "undo puts the binding back on stop 1"
    );
}

#[test]
fn reordering_stops_moves_each_binding_with_its_stop() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let (_, _, brand) = f.brand();
    f.run(vec![bind_stop(frame, 0, Some(brand))]).unwrap();

    // The red stop (old index 0, bound) moves to the end; the blue one comes first.
    update_stops(
        &mut f,
        frame,
        vec![
            stop(0.0, "#0000FFFF", Some(1)),
            stop(1.0, "#FF0000FF", Some(0)),
        ],
    )
    .unwrap();

    let data = f.data(frame);
    assert!(
        bound_to(data, 1, brand),
        "the binding follows the red stop to index 1"
    );
    assert!(unbound(data, 0), "the blue stop stays unbound");
    assert_rgb(
        stop_rgb(&first_fill(data).get("stops").unwrap().items()[1]),
        (1.0, 0.0, 0.0),
        "index 1 is still the red stop",
    );

    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert!(bound_to(&reopened.node(frame).unwrap().data, 1, brand));
}

#[test]
fn removing_a_stop_drops_only_its_binding() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let (_, _, brand) = f.brand();
    update_stops(
        &mut f,
        frame,
        vec![
            stop(0.0, "#FF0000FF", Some(0)),
            stop(0.5, "#00FF00FF", None),
            stop(1.0, "#0000FFFF", Some(1)),
        ],
    )
    .unwrap();
    f.run(vec![bind_stop(frame, 0, Some(brand))]).unwrap();
    f.run(vec![bind_stop(frame, 2, Some(brand))]).unwrap();
    assert_eq!(bound_count(f.data(frame)), 2);

    // Remove the red stop (bound): the green stop stays unbound and the blue one keeps its binding.
    update_stops(
        &mut f,
        frame,
        vec![
            stop(0.5, "#00FF00FF", Some(1)),
            stop(1.0, "#0000FFFF", Some(2)),
        ],
    )
    .unwrap();

    let data = f.data(frame);
    assert_eq!(first_fill(data).get("stops").unwrap().items().len(), 2);
    assert_eq!(
        bound_count(data),
        1,
        "only the removed stop's binding is gone"
    );
    assert!(unbound(data, 0));
    assert!(bound_to(data, 1, brand));
}

#[test]
fn a_stop_map_that_names_a_missing_or_repeated_stop_is_refused() {
    let mut f = Fx::new();
    let frame = f.gradient_frame();
    let (_, _, brand) = f.brand();
    f.run(vec![bind_stop(frame, 1, Some(brand))]).unwrap();

    assert!(
        update_stops(
            &mut f,
            frame,
            vec![
                stop(0.0, "#FF0000FF", Some(2)),
                stop(1.0, "#0000FFFF", Some(1))
            ]
        )
        .is_err(),
        "old stop 2 does not exist in a two-stop gradient"
    );
    assert!(
        update_stops(
            &mut f,
            frame,
            vec![
                stop(0.0, "#FF0000FF", Some(1)),
                stop(1.0, "#0000FFFF", Some(1))
            ]
        )
        .is_err(),
        "old stop 1 is named twice"
    );
    let data = f.data(frame);
    assert_eq!(first_fill(data).get("stops").unwrap().items().len(), 2);
    assert!(bound_to(data, 1, brand), "a refused map changes nothing");
}
