//! Shared helpers for `figstudio-fig` editing, layout, component, and clipboard integration tests.
#![allow(
    dead_code,
    reason = "each integration suite uses a different subset of these helpers"
)]

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
use figstudio_fig::resolve::resolve_instance;
use figstudio_fig::{Document, FigError, Guid, Obj, Val, intern};

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

pub fn open_fixture(name: &str) -> (Document, History) {
    (Document::open(fixture(name)).unwrap(), History::new(64))
}

pub fn open_doc(name: &str) -> (Document, Guid, History) {
    let doc = Document::open(fixture(name)).unwrap();
    let page = doc.pages[0];
    (doc, page, History::new(64))
}

pub fn open_doc_with_new_page(name: &str, page_name: &str) -> (Document, Guid, History) {
    let mut doc = Document::open(fixture(name)).unwrap();
    let mut history = History::new(64);
    let page = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: page_name.into(),
        }],
    )[0];
    (doc, page, history)
}

pub fn try_run_ops(
    doc: &mut Document,
    history: &mut History,
    ops: &[EditOp],
) -> Result<Vec<Guid>, FigError> {
    let (report, _) = execute_edit_ops(doc, history, ops, Some("test"), None, false)?;
    assert!(report.applied);
    Ok(report.created_ids)
}

pub fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    try_run_ops(doc, history, ops).unwrap()
}

pub fn assert_atomic_err(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> FigError {
    let rev_before = doc.revision;
    let nodes_before = doc.nodes.len();
    let pages_before = doc.pages.clone();
    let blobs_before = doc.blobs.len();
    let undo_before = history.undo_len();
    let bytes_before = doc.to_bytes().unwrap();
    let err = execute_edit_ops(doc, history, ops, Some("bad"), None, false)
        .expect_err("expected edit batch to fail atomically");
    assert_eq!(doc.revision, rev_before);
    assert_eq!(doc.nodes.len(), nodes_before);
    assert_eq!(doc.pages, pages_before);
    assert_eq!(doc.blobs.len(), blobs_before);
    assert_eq!(history.undo_len(), undo_before);
    assert_eq!(doc.to_bytes().unwrap(), bytes_before);
    err
}

pub fn assert_atomic_err_contains(
    doc: &mut Document,
    history: &mut History,
    ops: &[EditOp],
    expected_substr: &str,
) {
    let err = assert_atomic_err(doc, history, ops);
    let msg = err.to_string();
    assert!(
        msg.contains(expected_substr),
        "expected error containing {expected_substr:?}, got {msg:?}"
    );
}

pub fn shape_op(
    kind: &str,
    parent: Guid,
    name: Option<&str>,
    [x, y, width, height]: [f64; 4],
    fill_hex: Option<&str>,
) -> EditOp {
    EditOp::CreateShape {
        id: None,
        kind: kind.into(),
        parent,
        name: name.map(str::to_owned),
        x,
        y,
        width,
        height,
        corner_radius: 0.0,
        fill_hex: fill_hex.map(str::to_owned),
        count: None,
        star_inner_scale: None,
    }
}

pub fn create_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    rect: [f64; 4],
) -> Guid {
    run_ops(
        doc,
        history,
        &[shape_op(kind, parent, None, rect, Some("#336699"))],
    )[0]
}

pub fn create_named_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    name: Option<&str>,
    rect: [f64; 4],
) -> Guid {
    run_ops(
        doc,
        history,
        &[shape_op(kind, parent, name, rect, Some("#cccccc"))],
    )[0]
}

pub fn text_op(parent: Guid, x: f64, y: f64, characters: &str) -> EditOp {
    EditOp::CreateText {
        id: None,
        parent,
        x,
        y,
        characters: characters.into(),
        font_family: "Inter".into(),
        font_style: "Regular".into(),
        font_size: 12.0,
        fill_hex: "#111111".into(),
    }
}

pub fn create_text(doc: &mut Document, history: &mut History, parent: Guid, chars: &str) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateText {
            id: None,
            parent,
            x: 0.0,
            y: 0.0,
            characters: chars.into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 14.0,
            fill_hex: "#111827".into(),
        }],
    )[0]
}

pub fn create_named_text(
    doc: &mut Document,
    history: &mut History,
    parent: Guid,
    name: &str,
    chars: &str,
) -> Guid {
    let id = create_text(doc, history, parent, chars);
    run_ops(
        doc,
        history,
        &[EditOp::Rename {
            target: id,
            name: name.into(),
        }],
    );
    id
}

/// Creates a frame with a text child on page 0, converts it to a component, and instantiates it.
pub fn component_with_instance(doc: &mut Document, history: &mut History) -> (Guid, Guid, Guid) {
    let page = doc.pages[0];
    let frame = run_ops(
        doc,
        history,
        &[shape_op("FRAME", page, None, [0.0, 0.0, 40.0, 30.0], None)],
    )[0];
    let text = run_ops(doc, history, &[text_op(frame, 4.0, 4.0, "Label")])[0];
    run_ops(doc, history, &[EditOp::CreateComponent { frame }]);
    let instance = run_ops(
        doc,
        history,
        &[EditOp::InstantiateComponent {
            symbol: frame,
            parent: page,
            x: 200.0,
            y: 0.0,
        }],
    )[0];
    (frame, text, instance)
}

pub fn pos_of(doc: &Document, id: Guid) -> (f64, f64) {
    let data = &doc.node(id).unwrap().data;
    (
        f64::from(
            data.path(&["transform", "m02"])
                .and_then(Val::as_f32)
                .unwrap(),
        ),
        f64::from(
            data.path(&["transform", "m12"])
                .and_then(Val::as_f32)
                .unwrap(),
        ),
    )
}

pub fn size_of(doc: &Document, id: Guid) -> (f64, f64) {
    let data = &doc.node(id).unwrap().data;
    (
        f64::from(data.path(&["size", "x"]).and_then(Val::as_f32).unwrap()),
        f64::from(data.path(&["size", "y"]).and_then(Val::as_f32).unwrap()),
    )
}

pub fn assert_pair_near(actual: (f64, f64), expected: (f64, f64), label: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 1e-3 && (actual.1 - expected.1).abs() < 1e-3,
        "{label}: expected {expected:?}, got {actual:?}"
    );
}

pub fn node_val(
    id: Guid,
    kind: &str,
    name: &str,
    parent: Option<(Guid, &str)>,
    extra: &[(&str, Val)],
) -> Val {
    let mut obj = Obj::new();
    obj.insert("guid", id.to_val());
    obj.insert("type", Val::Enum(intern(kind)));
    obj.insert("name", Val::Str(name.into()));
    obj.insert("phase", Val::Enum(intern("CREATED")));
    obj.insert("visible", Val::Bool(true));
    if let Some((p, pos)) = parent {
        obj.insert(
            "parentIndex",
            Val::Obj(Obj::from([
                ("guid", p.to_val()),
                ("position", Val::Str(pos.into())),
            ])),
        );
    }
    for (k, v) in extra {
        obj.insert(k, v.clone());
    }
    Val::Obj(obj)
}

pub fn text_data(s: &str) -> Val {
    Val::Obj(Obj::from([("characters", Val::Str(s.into()))]))
}

pub fn guid_path(guids: &[Guid]) -> Val {
    Val::Obj(Obj::from([(
        "guids",
        Val::Arr(guids.iter().map(|g| g.to_val()).collect()),
    )]))
}

pub fn override_paths(doc: &Document, instance: Guid, field: &[&str]) -> Vec<Vec<Guid>> {
    doc.node(instance)
        .unwrap()
        .data
        .path(field)
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .map(|e| {
            e.path(&["guidPath", "guids"])
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .filter_map(Val::as_guid)
                .collect()
        })
        .collect()
}

pub fn symbol_of(doc: &Document, instance: Guid) -> Guid {
    doc.node(instance)
        .unwrap()
        .data
        .path(&["symbolData", "symbolID"])
        .and_then(Val::as_guid)
        .unwrap()
}

pub fn set_chars(
    doc: &mut Document,
    history: &mut History,
    instance: Guid,
    path: &[Guid],
    chars: &str,
) {
    run_ops(
        doc,
        history,
        &[EditOp::SetInstanceOverride {
            instance,
            override_path: path.to_vec(),
            characters: Some(chars.into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );
}

pub fn resolved_texts(doc: &Document, instance: Guid) -> Vec<String> {
    let walk = resolve_instance(doc, instance).unwrap();
    assert_eq!(
        walk.skipped_instances, 0,
        "instance {instance} must expand without missing components"
    );
    walk.nodes
        .iter()
        .filter(|r| r.data.text("type") == Some("TEXT"))
        .filter_map(|r| {
            r.data
                .path(&["textData", "characters"])
                .and_then(Val::as_str)
                .map(str::to_owned)
        })
        .collect()
}

pub fn prop_def(def_id: Guid, name: &str, kind: &str, initial_val: Obj) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
        ("type", Val::Enum(intern(kind))),
        ("initialValue", Val::Obj(initial_val)),
    ]))
}

pub fn swap_prop_def(def_id: Guid, name: &str, default_sym: Guid) -> Val {
    prop_def(
        def_id,
        name,
        "INSTANCE_SWAP",
        Obj::from([("guidValue", default_sym.to_val())]),
    )
}

pub fn text_prop_def(def_id: Guid, name: &str, default_text: &str) -> Val {
    prop_def(
        def_id,
        name,
        "TEXT",
        Obj::from([("textValue", text_data(default_text))]),
    )
}

pub fn prop_ref(def_id: Guid, field: &str) -> Val {
    Val::Arr(vec![Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("componentPropNodeField", Val::Enum(intern(field))),
    ]))])
}

pub fn swap_prop_ref(def_id: Guid) -> Val {
    prop_ref(def_id, "OVERRIDDEN_SYMBOL_ID")
}

pub fn text_prop_ref(def_id: Guid) -> Val {
    prop_ref(def_id, "TEXT_DATA")
}

pub fn swap_prop_assignment(def_id: Guid, target_sym: Guid) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "value",
            Val::Obj(Obj::from([("guidValue", target_sym.to_val())])),
        ),
    ]))
}

pub fn text_prop_assignment(def_id: Guid, chars: &str) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "value",
            Val::Obj(Obj::from([("textValue", text_data(chars))])),
        ),
    ]))
}
