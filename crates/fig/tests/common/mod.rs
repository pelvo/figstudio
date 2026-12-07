//! Shared helpers for `figstudio-fig` editing, layout, component, and clipboard integration tests.
#![allow(
    dead_code,
    reason = "each integration suite uses a different subset of these helpers"
)]

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;

use figstudio_fig::archive;
use figstudio_fig::clipboard::paste_kiwi_into;
use figstudio_fig::edit::fractional::between as fractional_between;
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::resolve::{InstancePath, resolve_instance, resolve_path};
use figstudio_fig::{Document, FigError, Guid, Node, Obj, Val, intern};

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

pub fn bool_prop_def(def_id: Guid, name: &str, default_val: bool) -> Val {
    prop_def(
        def_id,
        name,
        "BOOL",
        Obj::from([("boolValue", Val::Bool(default_val))]),
    )
}

pub fn bool_prop_ref(def_id: Guid) -> Val {
    prop_ref(def_id, "VISIBLE")
}

pub fn bool_prop_assignment(def_id: Guid, val: bool) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "value",
            Val::Obj(Obj::from([("boolValue", Val::Bool(val))])),
        ),
    ]))
}

pub fn prop_ref_entry(def_id: Guid, field: &str) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("componentPropNodeField", Val::Enum(intern(field))),
    ]))
}

pub fn inherited_prop_def(
    def_id: Guid,
    name: Option<&str>,
    kind: Option<&str>,
    parent_def_id: Guid,
) -> Val {
    let mut obj = Obj::new();
    obj.insert("id", def_id.to_val());
    if let Some(n) = name {
        obj.insert("name", Val::Str(n.into()));
    }
    if let Some(k) = kind {
        obj.insert("type", Val::Enum(intern(k)));
    }
    obj.insert("parentPropDefId", parent_def_id.to_val());
    Val::Obj(obj)
}

pub fn solid_color_val(r: f64, g: f64, b: f64) -> Val {
    Val::Obj(Obj::from([
        ("r", Val::Float(r)),
        ("g", Val::Float(g)),
        ("b", Val::Float(b)),
        ("a", Val::Float(1.0)),
    ]))
}

pub fn color_var_paints(var_id: Guid) -> Val {
    Val::Arr(vec![Val::Obj(Obj::from([
        ("type", Val::Enum(intern("SOLID"))),
        ("visible", Val::Bool(true)),
        ("color", solid_color_val(0.5, 0.5, 0.5)),
        (
            "colorVar",
            Val::Obj(Obj::from([
                ("dataType", Val::Enum(intern("ALIAS"))),
                ("resolvedDataType", Val::Enum(intern("COLOR"))),
                (
                    "value",
                    Val::Obj(Obj::from([(
                        "alias",
                        Val::Obj(Obj::from([("guid", var_id.to_val())])),
                    )])),
                ),
            ])),
        ),
    ]))])
}

pub fn symbol_data(sym_id: Guid, overrides: Vec<Val>) -> Val {
    let mut obj = Obj::new();
    obj.insert("symbolID", sym_id.to_val());
    if !overrides.is_empty() {
        obj.insert("symbolOverrides", Val::Arr(overrides));
    }
    Val::Obj(obj)
}

pub fn symbol_data_scaled(sym_id: Guid, overrides: Vec<Val>, uniform_scale: f64) -> Val {
    let mut obj = Obj::new();
    obj.insert("symbolID", sym_id.to_val());
    obj.insert("uniformScaleFactor", Val::Float(uniform_scale));
    if !overrides.is_empty() {
        obj.insert("symbolOverrides", Val::Arr(overrides));
    }
    Val::Obj(obj)
}

pub fn override_entry(path: &[Guid], extra: &[(&str, Val)]) -> Val {
    let mut obj = Obj::new();
    obj.insert("guidPath", guid_path(path));
    for (k, v) in extra {
        obj.insert(k, v.clone());
    }
    Val::Obj(obj)
}

pub fn swap_override(path: &[Guid], target: Guid) -> Val {
    override_entry(path, &[("overriddenSymbolID", target.to_val())])
}

pub fn text_override(path: &[Guid], chars: &str) -> Val {
    override_entry(path, &[("textData", text_data(chars))])
}

pub fn prop_assign_override(path: &[Guid], assigns: Vec<Val>) -> Val {
    override_entry(path, &[("componentPropAssignments", Val::Arr(assigns))])
}

pub fn paste_kiwi(dst: &mut Document, kiwi: &[u8], parent: Guid) -> Vec<Guid> {
    let (txn, pasted) = paste_kiwi_into(dst, kiwi, parent, (0.0, 0.0)).unwrap();
    History::new(4).execute(dst, txn).unwrap();
    pasted
}

pub fn create_component(
    doc: &mut Document,
    history: &mut History,
    parent: Guid,
    name: Option<&str>,
    rect: [f64; 4],
) -> Guid {
    let frame = create_named_shape(doc, history, "FRAME", parent, name, rect);
    run_ops(doc, history, &[EditOp::CreateComponent { frame }]);
    frame
}

pub fn create_text_component(
    doc: &mut Document,
    history: &mut History,
    parent: Guid,
    rect: [f64; 4],
    chars: &str,
) -> (Guid, Guid) {
    let frame = create_shape(doc, history, "FRAME", parent, rect);
    let text = create_text(doc, history, frame, chars);
    run_ops(doc, history, &[EditOp::CreateComponent { frame }]);
    (frame, text)
}

pub fn instantiate(
    doc: &mut Document,
    history: &mut History,
    symbol: Guid,
    parent: Guid,
    [x, y]: [f64; 2],
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::InstantiateComponent {
            symbol,
            parent,
            x,
            y,
        }],
    )[0]
}

pub fn apply_field(doc: &mut Document, target: Guid, field: &str, val: Val) {
    let mut txn = Txn::new("test set field");
    txn.set_field(target, field, val);
    doc.apply_txn(&txn).unwrap();
}

pub fn resolved_text_at(doc: &Document, path: &[Guid]) -> Option<String> {
    let resolved = resolve_path(doc, &InstancePath(path.to_vec()))?;
    resolved
        .data
        .path(&["textData", "characters"])
        .and_then(Val::as_str)
        .map(str::to_owned)
}

/// Builds a binary fan-out chain of nested components of height `depth`
/// (`2^(depth + 1) - 1` expanded nodes from only `3 * depth + 2` stored nodes).
pub fn build_fanout_chain(
    doc: &mut Document,
    history: &mut History,
    parent: Guid,
    depth: usize,
) -> Guid {
    let mut current = create_component(doc, history, parent, Some("Leaf"), [0.0, 0.0, 20.0, 20.0]);
    for level in 0..depth {
        let level_frame = create_named_shape(
            doc,
            history,
            "FRAME",
            parent,
            Some(&format!("Level{level}")),
            [0.0, 0.0, 40.0, 40.0],
        );
        instantiate(doc, history, current, level_frame, [0.0, 0.0]);
        instantiate(doc, history, current, level_frame, [20.0, 0.0]);
        run_ops(
            doc,
            history,
            &[EditOp::CreateComponent { frame: level_frame }],
        );
        current = level_frame;
    }
    current
}

pub fn auto_layout_op(target: Guid, mode: &str, spacing: f64, padding: f64, hug: bool) -> EditOp {
    let sizing = if hug { "HUG" } else { "FIXED" };
    EditOp::SetAutoLayout {
        target,
        mode: mode.into(),
        spacing,
        counter_spacing: None,
        padding_top: padding,
        padding_right: padding,
        padding_bottom: padding,
        padding_left: padding,
        primary_sizing: Some(sizing.into()),
        counter_sizing: Some(sizing.into()),
        primary_align: None,
        counter_align: None,
        wrap: None,
    }
}

pub fn create_union(
    doc: &mut Document,
    history: &mut History,
    parent: Guid,
    [x, y, w, h]: [f64; 4],
) -> Guid {
    let a = create_shape(doc, history, "RECTANGLE", parent, [x, y, w * 0.6, h]);
    let b = create_shape(
        doc,
        history,
        "RECTANGLE",
        parent,
        [x + w * 0.4, y, w * 0.6, h],
    );
    run_ops(
        doc,
        history,
        &[EditOp::BooleanCombine {
            id: None,
            operation: "UNION".into(),
            operands: vec![a, b],
            name: None,
        }],
    )[0]
}

/// Fluent builder for synthetic Kiwi-backed `Document` fixtures with auto-generated fractional
/// child positions per parent.
pub struct SynthDoc {
    fixture: String,
    nodes: Vec<Val>,
    last_pos: HashMap<Guid, String>,
}

impl SynthDoc {
    pub fn new(fixture_name: &str) -> Self {
        let mut s = Self {
            fixture: fixture_name.into(),
            nodes: Vec::new(),
            last_pos: HashMap::new(),
        };
        s.nodes
            .push(node_val(Guid(0, 0), "DOCUMENT", "Document", None, &[]));
        s.node(Guid(0, 1), "CANVAS", "Page 1", Guid(0, 0), &[]);
        s
    }

    pub fn page(&self) -> Guid {
        Guid(0, 1)
    }

    fn next_pos(&mut self, parent: Guid) -> String {
        let prev = self.last_pos.get(&parent).map(String::as_str);
        let pos = fractional_between(prev, None);
        self.last_pos.insert(parent, pos.clone());
        pos
    }

    pub fn node(
        &mut self,
        id: Guid,
        kind: &str,
        name: &str,
        parent: Guid,
        extra: &[(&str, Val)],
    ) -> &mut Self {
        let pos = self.next_pos(parent);
        self.nodes
            .push(node_val(id, kind, name, Some((parent, &pos)), extra));
        self
    }

    pub fn node_at(
        &mut self,
        id: Guid,
        kind: &str,
        name: &str,
        parent: Guid,
        pos: &str,
        extra: &[(&str, Val)],
    ) -> &mut Self {
        self.nodes
            .push(node_val(id, kind, name, Some((parent, pos)), extra));
        self
    }

    pub fn symbol(
        &mut self,
        id: Guid,
        name: &str,
        key: Option<&str>,
        extra: &[(&str, Val)],
    ) -> &mut Self {
        let mut fields: Vec<(&str, Val)> = Vec::with_capacity(extra.len() + 1);
        if let Some(k) = key {
            fields.push(("key", Val::Str(k.into())));
        }
        fields.extend_from_slice(extra);
        self.node(id, "SYMBOL", name, self.page(), &fields)
    }

    pub fn text(
        &mut self,
        id: Guid,
        parent: Guid,
        name: &str,
        chars: &str,
        extra: &[(&str, Val)],
    ) -> &mut Self {
        let mut fields: Vec<(&str, Val)> = Vec::with_capacity(extra.len() + 1);
        fields.push(("textData", text_data(chars)));
        fields.extend_from_slice(extra);
        self.node(id, "TEXT", name, parent, &fields)
    }

    pub fn text_symbol(
        &mut self,
        sym_id: Guid,
        txt_id: Guid,
        name: &str,
        key: Option<&str>,
        chars: &str,
    ) -> &mut Self {
        self.symbol(sym_id, name, key, &[])
            .text(txt_id, sym_id, "Label", chars, &[])
    }

    pub fn instance(
        &mut self,
        id: Guid,
        parent: Guid,
        name: &str,
        sym: Guid,
        extra: &[(&str, Val)],
    ) -> &mut Self {
        self.instance_overrides(id, parent, name, sym, Vec::new(), extra)
    }

    pub fn instance_overrides(
        &mut self,
        id: Guid,
        parent: Guid,
        name: &str,
        sym: Guid,
        overrides: Vec<Val>,
        extra: &[(&str, Val)],
    ) -> &mut Self {
        let mut fields: Vec<(&str, Val)> = Vec::with_capacity(extra.len() + 1);
        fields.push(("symbolData", symbol_data(sym, overrides)));
        fields.extend_from_slice(extra);
        self.node(id, "INSTANCE", name, parent, &fields)
    }

    pub fn style(
        &mut self,
        id: Guid,
        name: &str,
        style_type: &str,
        key: Option<&str>,
        extra: &[(&str, Val)],
    ) -> &mut Self {
        let mut fields: Vec<(&str, Val)> = Vec::with_capacity(extra.len() + 2);
        fields.push(("styleType", Val::Enum(intern(style_type))));
        if let Some(k) = key {
            fields.push(("key", Val::Str(k.into())));
        }
        fields.extend_from_slice(extra);
        self.node(id, "STYLE", name, self.page(), &fields)
    }

    pub fn var_collection(
        &mut self,
        id: Guid,
        name: &str,
        mode_id: Guid,
        key: Option<&str>,
    ) -> &mut Self {
        let mut fields: Vec<(&str, Val)> = Vec::with_capacity(2);
        if let Some(k) = key {
            fields.push(("key", Val::Str(k.into())));
        }
        fields.push((
            "variableSetModes",
            Val::Arr(vec![Val::Obj(Obj::from([
                ("id", mode_id.to_val()),
                ("name", Val::Str("Default".into())),
                ("sortPosition", Val::Str("!".into())),
            ]))]),
        ));
        self.node(id, "VARIABLE_SET", name, self.page(), &fields)
    }

    pub fn color_var(
        &mut self,
        id: Guid,
        col: Guid,
        mode_id: Guid,
        name: &str,
        key: Option<&str>,
        (r, g, b): (f64, f64, f64),
    ) -> &mut Self {
        let val_data = Val::Obj(Obj::from([
            ("dataType", Val::Enum(intern("COLOR"))),
            ("resolvedDataType", Val::Enum(intern("COLOR"))),
            (
                "value",
                Val::Obj(Obj::from([("colorValue", solid_color_val(r, g, b))])),
            ),
        ]));
        self.var_node(id, col, mode_id, name, key, "COLOR", val_data)
    }

    pub fn float_var(
        &mut self,
        id: Guid,
        col: Guid,
        mode_id: Guid,
        name: &str,
        key: Option<&str>,
        val: f64,
    ) -> &mut Self {
        let val_data = Val::Obj(Obj::from([
            ("dataType", Val::Enum(intern("FLOAT"))),
            ("resolvedDataType", Val::Enum(intern("FLOAT"))),
            (
                "value",
                Val::Obj(Obj::from([("floatValue", Val::Float(val))])),
            ),
        ]));
        self.var_node(id, col, mode_id, name, key, "FLOAT", val_data)
    }

    pub fn alias_var(
        &mut self,
        id: Guid,
        col: Guid,
        mode_id: Guid,
        name: &str,
        key: Option<&str>,
        target: Guid,
    ) -> &mut Self {
        let val_data = Val::Obj(Obj::from([
            ("dataType", Val::Enum(intern("ALIAS"))),
            ("resolvedDataType", Val::Enum(intern("COLOR"))),
            (
                "value",
                Val::Obj(Obj::from([(
                    "alias",
                    Val::Obj(Obj::from([("guid", target.to_val())])),
                )])),
            ),
        ]));
        self.var_node(id, col, mode_id, name, key, "COLOR", val_data)
    }

    #[expect(clippy::too_many_arguments, reason = "internal test-builder helper")]
    fn var_node(
        &mut self,
        id: Guid,
        col: Guid,
        mode_id: Guid,
        name: &str,
        key: Option<&str>,
        resolved_type: &str,
        variable_data: Val,
    ) -> &mut Self {
        let mut fields: Vec<(&str, Val)> = Vec::with_capacity(4);
        if let Some(k) = key {
            fields.push(("key", Val::Str(k.into())));
        }
        fields.push((
            "variableSetID",
            Val::Obj(Obj::from([("guid", col.to_val())])),
        ));
        fields.push(("variableResolvedType", Val::Enum(intern(resolved_type))));
        fields.push((
            "variableDataValues",
            Val::Obj(Obj::from([(
                "entries",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("modeID", mode_id.to_val()),
                    ("variableData", variable_data),
                ]))]),
            )])),
        ));
        self.node(id, "VARIABLE", name, self.page(), &fields)
    }

    pub fn build(self) -> Document {
        let mut doc = Document::open(fixture(&self.fixture)).unwrap();
        let nodes: Vec<Node> = self
            .nodes
            .into_iter()
            .map(|v| Node::from_data(v).unwrap())
            .collect();
        doc.set_nodes(nodes).unwrap();
        doc
    }
}

pub fn deflate_raw_with_crc(plain: &[u8]) -> (Vec<u8>, u32) {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(plain).unwrap();
    let compressed = enc.finish().unwrap();
    let mut crc = flate2::Crc::new();
    crc.update(plain);
    (compressed, crc.sum())
}

/// Patches an initially-Stored ZIP entry in-place to declare Deflate (`method = 8`), `expected_crc`,
/// and `uncomp_len` in both the central directory and local header.
pub fn patch_zip_entry_deflate(
    bytes: &mut [u8],
    entry_name: &str,
    uncomp_len: u32,
    expected_crc: u32,
) {
    let file_len = bytes.len() as u64;
    let tail_len = archive::TAIL_LEN.min(file_len) as usize;
    let (cd_offset, cd_size) =
        archive::central_directory(&bytes[bytes.len() - tail_len..], file_len).unwrap();
    let cd_start = usize::try_from(cd_offset).unwrap();
    let cd_end = cd_start + usize::try_from(cd_size).unwrap();

    let mut at = cd_start;
    let mut patched = false;
    while at + 46 <= cd_end {
        assert_eq!(&bytes[at..at + 4], &[0x50, 0x4b, 0x01, 0x02]);
        let name_len = usize::from(u16::from_le_bytes(
            bytes[at + 28..at + 30].try_into().unwrap(),
        ));
        let extra_len = usize::from(u16::from_le_bytes(
            bytes[at + 30..at + 32].try_into().unwrap(),
        ));
        let comment_len = usize::from(u16::from_le_bytes(
            bytes[at + 32..at + 34].try_into().unwrap(),
        ));
        if &bytes[at + 46..at + 46 + name_len] == entry_name.as_bytes() {
            let local_off = usize::try_from(u32::from_le_bytes(
                bytes[at + 42..at + 46].try_into().unwrap(),
            ))
            .unwrap();
            assert_eq!(&bytes[local_off..local_off + 4], &[0x50, 0x4b, 0x03, 0x04]);
            bytes[at + 10..at + 12].copy_from_slice(&8u16.to_le_bytes());
            bytes[at + 16..at + 20].copy_from_slice(&expected_crc.to_le_bytes());
            bytes[at + 24..at + 28].copy_from_slice(&uncomp_len.to_le_bytes());
            bytes[local_off + 8..local_off + 10].copy_from_slice(&8u16.to_le_bytes());
            bytes[local_off + 14..local_off + 18].copy_from_slice(&expected_crc.to_le_bytes());
            bytes[local_off + 22..local_off + 26].copy_from_slice(&uncomp_len.to_le_bytes());
            patched = true;
            break;
        }
        at += 46 + name_len + extra_len + comment_len;
    }
    assert!(
        patched,
        "ZIP entry {entry_name:?} must be found and patched"
    );
}

/// Rewrites a comment-free ZIP archive's trailing EOCD into a ZIP64 EOCD + ZIP64 Locator +
/// sentinel EOCD declaring `declared_entries` while keeping the central directory unchanged.
pub fn with_zip64_eocd(base: &[u8], declared_entries: u64) -> Vec<u8> {
    let eocd_at = base.len() - 22;
    assert_eq!(&base[eocd_at..eocd_at + 4], &0x0605_4b50u32.to_le_bytes());
    let cd_size = u64::from(u32::from_le_bytes(
        base[eocd_at + 12..eocd_at + 16].try_into().unwrap(),
    ));
    let cd_offset = u64::from(u32::from_le_bytes(
        base[eocd_at + 16..eocd_at + 20].try_into().unwrap(),
    ));

    let mut out = base[..eocd_at].to_vec();
    let z64_off = out.len() as u64;
    out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
    out.extend_from_slice(&44u64.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&declared_entries.to_le_bytes());
    out.extend_from_slice(&declared_entries.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&z64_off.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
