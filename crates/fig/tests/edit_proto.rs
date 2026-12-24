//! Masks, layout grids, export settings and prototype ops.

use std::path::PathBuf;

use figstudio_fig::edit::{
    Action, Condition, EditOp, History, ReactionSpec, Trigger, VarValue, execute_edit_ops,
};
use figstudio_fig::{Document, Guid, Val};

struct Fx {
    doc: Document,
    h: History,
    page: Guid,
}

impl Fx {
    fn new() -> Fx {
        let doc = Document::open(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig"),
        )
        .unwrap();
        let page = doc.pages[0];
        Fx {
            doc,
            h: History::new(20),
            page,
        }
    }

    fn json(&mut self, op: serde_json::Value) -> Result<Vec<Guid>, String> {
        let op: EditOp = serde_json::from_value(op).map_err(|e| e.to_string())?;
        execute_edit_ops(&mut self.doc, &mut self.h, &[op], None, None, false)
            .map(|r| r.0.created_ids)
            .map_err(|e| e.to_string())
    }

    fn frame(&mut self, x: f64) -> Guid {
        let page = self.page.to_string();
        self.json(
            serde_json::json!({ "op": "create_shape", "kind": "FRAME", "parent": page,
            "x": x, "y": 0, "width": 200, "height": 100 }),
        )
        .unwrap()[0]
    }

    fn data(&self, id: Guid) -> &Val {
        &self.doc.node(id).unwrap().data
    }
}

#[test]
fn editing_one_export_preserves_its_flags_and_removing_another_keeps_the_right_row() {
    use serde_json::json;
    let mut f = Fx::new();
    let frame = f.frame(0.);
    let id = frame.to_string();
    f.json(
        json!({"op":"patch_raw", "target": id, "set":{"exportSettings":[
            {"imageType":"PNG","suffix":"-small","contentsOnly":true},
            {"imageType":"JPEG","suffix":"-large","contentsOnly":false,"useAbsoluteBounds":true,
            "constraint":{"type":"CONTENT_HEIGHT","value":200}}
        ]}}),
    )
    .unwrap();
    let before = f.doc.to_bytes().unwrap();
    let edit = |index, setting: serde_json::Value| json!({"op":"edit_export_setting","target":id,"index":index,"setting":setting});
    f.json(edit(
        1,
        json!({"format":"jpg","width":640,"suffix":"-wide"}),
    ))
    .unwrap();
    let saved = f.doc.to_bytes().unwrap();
    for invalid in [
        edit(5, json!(null)),
        edit(0, json!({"format":"png","height":0})),
    ] {
        assert!(f.json(invalid).is_err());
        assert_eq!(f.doc.to_bytes().unwrap(), saved);
    }
    f.json(edit(0, json!(null))).unwrap();
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    let rows = reopened
        .node(frame)
        .unwrap()
        .data
        .get("exportSettings")
        .unwrap()
        .items();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text("suffix"), Some("-wide"));
    assert_eq!(rows[0].flag("contentsOnly"), Some(false));
    assert_eq!(rows[0].flag("useAbsoluteBounds"), Some(true));
    assert_eq!(rows[0].get("constraint").unwrap().num("value"), Some(640.));
    f.h.undo(&mut f.doc).unwrap();
    assert_eq!(f.doc.to_bytes().unwrap(), saved);
    f.h.undo(&mut f.doc).unwrap();
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

/// `Fx` on the motion fixture, whose schema stores a row's `backgroundType` (`structure.fig`'s does not).
fn motion_fx() -> Fx {
    let mut f = Fx::new();
    f.doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/motion.fig"),
    )
    .unwrap();
    f.page = f.doc.pages[0];
    f
}

fn export_row(doc: &Document, frame: Guid) -> Val {
    doc.node(frame)
        .unwrap()
        .data
        .get("exportSettings")
        .unwrap()
        .items()[0]
        .clone()
}

#[test]
fn export_row_background_type_is_preserved_and_absolute_bounds_round_trip() {
    use serde_json::json;
    let mut f = motion_fx();
    let frame = f.frame(0.);
    let id = frame.to_string();
    let edit = |setting: serde_json::Value| json!({"op":"edit_export_setting","target":id,"index":0,"setting":setting});
    f.json(edit(json!({"format":"png","scale":1.0}))).unwrap();
    let row = export_row(&f.doc, frame);
    assert_eq!(row.text("backgroundType"), None);
    assert_eq!(row.flag("useAbsoluteBounds"), Some(false));
    let mut states = vec![f.doc.to_bytes().unwrap()];
    f.json(edit(
        json!({"format":"png","scale":1.0,"background_type":"SOLID"}),
    ))
    .unwrap();
    assert_eq!(
        export_row(&f.doc, frame).text("backgroundType"),
        Some("SOLID")
    );
    states.push(f.doc.to_bytes().unwrap());
    f.json(edit(
        json!({"format":"png","scale":1.0,"background_type":"TRANSPARENT"}),
    ))
    .unwrap();
    assert_eq!(
        export_row(&f.doc, frame).text("backgroundType"),
        Some("TRANSPARENT")
    );
    states.push(f.doc.to_bytes().unwrap());
    f.json(edit(
        json!({"format":"png","scale":1.0,"contents_only":false}),
    ))
    .unwrap();
    assert_eq!(export_row(&f.doc, frame).flag("contentsOnly"), Some(false));
    states.push(f.doc.to_bytes().unwrap());
    f.json(edit(json!({"format":"png","width":80.0,"contents_only":false,"background_type":"TRANSPARENT","use_absolute_bounds":true}))).unwrap();
    let row = export_row(&f.doc, frame);
    assert_eq!(row.text("backgroundType"), Some("TRANSPARENT"));
    assert_eq!(row.flag("contentsOnly"), Some(false));
    assert_eq!(row.flag("useAbsoluteBounds"), Some(true));
    assert_eq!(row.get("constraint").unwrap().num("value"), Some(80.));
    states.push(f.doc.to_bytes().unwrap());
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    let row = export_row(&reopened, frame);
    assert_eq!(row.text("backgroundType"), Some("TRANSPARENT"));
    assert_eq!(row.flag("useAbsoluteBounds"), Some(true));
    for expected in states[..states.len() - 1].iter().rev() {
        f.h.undo(&mut f.doc).unwrap();
        assert_eq!(&f.doc.to_bytes().unwrap(), expected);
    }
}

#[test]
fn background_type_edit_is_refused_when_the_file_schema_has_no_field() {
    let mut f = Fx::new();
    let frame = f.frame(0.);
    let before = f.doc.to_bytes().unwrap();
    let err = f
        .json(serde_json::json!({"op":"edit_export_setting","target":frame.to_string(),"index":0,"setting":{"format":"png","scale":1.0,"background_type":"SOLID"}}))
        .unwrap_err();
    assert!(err.contains("backgroundType"), "{err}");
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

#[test]
fn masks_grids_and_exports_are_written_and_checked() {
    let mut f = Fx::new();
    let fr = f.frame(0.0);
    let id = fr.to_string();
    f.json(serde_json::json!({ "op": "set_mask", "target": id, "mask": "outline" }))
        .unwrap();
    assert_eq!(f.data(fr).flag("mask"), Some(true));
    assert_eq!(f.data(fr).text("maskType"), Some("OUTLINE"));
    f.json(serde_json::json!({ "op": "set_mask", "target": id, "mask": null }))
        .unwrap();
    assert_eq!(f.data(fr).flag("mask"), Some(false));
    assert!(f.data(fr).get("maskType").is_none());

    f.json(
        serde_json::json!({ "op": "set_layout_grids", "target": id, "grids": [
            { "pattern": "columns", "count": 12, "gutter": 16, "offset": 24 },
            { "pattern": "rows", "count": 4, "align": "center", "size": 20, "hex": "#0000FF33" },
            { "pattern": "grid", "size": 8 }
        ]}),
    )
    .unwrap();
    let grids = f.data(fr).get("layoutGrids").unwrap().items();
    assert_eq!(grids.len(), 3);
    assert_eq!(grids[0].text("axis"), Some("X"));
    assert_eq!(grids[0].num("numSections"), Some(12.0));
    assert_eq!(grids[1].text("type"), Some("CENTER"));
    assert_eq!(grids[2].text("pattern"), Some("GRID"));

    f.json(serde_json::json!({ "op": "set_export_settings", "target": id, "settings": [
        { "format": "png", "scale": 2, "suffix": "@2x" }, { "format": "svg", "height": 320 }, { "format": "jpg", "width": 640 }
    ]}))
    .unwrap();
    let ex = f.data(fr).get("exportSettings").unwrap().items();
    assert_eq!(
        ex[0].path(&["constraint", "value"]).and_then(Val::as_f32),
        Some(2.0)
    );
    assert_eq!(
        ex[1].path(&["constraint", "type"]).and_then(Val::as_str),
        Some("CONTENT_HEIGHT")
    );
    assert_eq!(
        ex[1].path(&["constraint", "value"]).and_then(Val::as_f32),
        Some(320.0)
    );
    assert_eq!(
        ex[2].path(&["constraint", "type"]).and_then(Val::as_str),
        Some("CONTENT_WIDTH")
    );
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        reopened
            .node(fr)
            .unwrap()
            .data
            .get("layoutGrids")
            .unwrap()
            .items()
            .len(),
        3
    );

    let r = f
        .json(
            serde_json::json!({ "op": "create_shape", "kind": "RECTANGLE",
        "parent": f.page.to_string(), "x": 0, "y": 0, "width": 10, "height": 10 }),
        )
        .unwrap()[0]
        .to_string();
    for bad in [
        serde_json::json!({ "op": "set_layout_grids", "target": r, "grids": [] }),
        serde_json::json!({ "op": "set_layout_grids", "target": id, "grids": [{ "pattern": "rows", "align": "diagonal" }] }),
        serde_json::json!({ "op": "set_export_settings", "target": id, "settings": [{ "format": "bmp" }] }),
        serde_json::json!({ "op": "set_export_settings", "target": id, "settings": [{ "format": "png", "scale": 2, "width": 10 }] }),
        serde_json::json!({ "op": "set_mask", "target": id, "mask": "sparkly" }),
    ] {
        assert!(f.json(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn swap_overlay_and_change_to_are_separate_figma_actions() {
    // Figma's Action menu has "Swap overlay" (stored `SWAP`) and "Change to" (`SWAP_STATE`);
    // the menu entry was read back from a file Figma saved.
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    f.json(serde_json::json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [
        { "trigger": { "type": "on_click" }, "actions": [{ "type": "swap", "to": b.to_string() }] },
        { "trigger": { "type": "on_click" }, "actions": [{ "type": "change_to", "to": b.to_string() }] }
    ]}))
    .unwrap();
    let rs = f.data(a).get("prototypeInteractions").unwrap().items();
    let nav = |i: usize| {
        rs[i].get("actions").unwrap().items()[0]
            .text("navigationType")
            .map(str::to_owned)
    };
    assert_eq!(
        (nav(0).as_deref(), nav(1).as_deref()),
        (Some("SWAP"), Some("SWAP_STATE"))
    );
    let read = figstudio_fig::edit::reactions_of(&f.doc, a).expect("both are readable");
    assert_eq!(
        (read[0].actions[0].clone(), read[1].actions[0].clone()),
        (
            figstudio_fig::edit::Action::Swap {
                to: b,
                transition: None
            },
            figstudio_fig::edit::Action::ChangeTo {
                to: b,
                transition: None
            }
        )
    );
}

#[test]
fn written_reactions_use_figmas_new_state_management() {
    // Figma shows "Old state management in use" (with an Update button) for an interaction
    // without `stateManagementVersion`; its Update also adds `transitionResetScrollPosition` to
    // navigate and overlay actions. Both were read from a file Figma saved after Update.
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    f.json(serde_json::json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [
        { "trigger": { "type": "on_click" }, "actions": [{ "type": "navigate", "to": b.to_string() }] },
        { "trigger": { "type": "on_click" }, "actions": [{ "type": "overlay", "to": b.to_string() }] },
        { "trigger": { "type": "on_click" }, "actions": [{ "type": "back" }] }
    ]}))
    .unwrap();
    let rs = f.data(a).get("prototypeInteractions").unwrap().items();
    for r in rs {
        assert_eq!(r.get("stateManagementVersion"), Some(&Val::Int(1)));
    }
    let reset =
        |i: usize| rs[i].get("actions").unwrap().items()[0].flag("transitionResetScrollPosition");
    assert_eq!(
        (reset(0), reset(1), reset(2)),
        (Some(true), Some(true), None)
    );
}

#[test]
fn reactions_flow_starts_and_scrolling_are_written_and_checked() {
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let (sa, sb) = (a.to_string(), b.to_string());
    f.json(serde_json::json!({ "op": "set_reactions", "target": sa, "reactions": [
        { "trigger": { "type": "on_click" }, "actions": [{ "type": "navigate", "to": sb }],
          "transition": "smart_animate", "duration": 0.3, "easing": "ease_out" },
        { "trigger": { "type": "after_timeout", "ms": 1500 }, "actions": [{ "type": "url", "url": "https://example.com" }] }
    ]}))
    .unwrap();
    let rs = f.data(a).get("prototypeInteractions").unwrap().items();
    assert_eq!(rs.len(), 2);
    let act = &rs[0].get("actions").unwrap().items()[0];
    assert_eq!(act.get("transitionNodeID").and_then(Val::as_guid), Some(b));
    assert_eq!(act.text("transitionType"), Some("SMART_ANIMATE"));
    assert_eq!(act.text("easingType"), Some("OUT_CUBIC"));
    assert_eq!(
        rs[1]
            .path(&["event", "transitionTimeout"])
            .and_then(Val::as_f32),
        Some(1.5)
    );
    assert_ne!(rs[0].get("id"), rs[1].get("id"));

    f.json(serde_json::json!({ "op": "set_flow_start", "frame": sa, "name": "Onboarding" }))
        .unwrap();
    assert!(f.data(a).get("prototypeStartingPoint").is_some());
    f.json(
        serde_json::json!({ "op": "set_scroll_behavior", "target": sa, "overflow": "vertical" }),
    )
    .unwrap();
    assert_eq!(f.data(a).text("scrollDirection"), Some("VERTICAL"));
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        reopened
            .node(a)
            .unwrap()
            .data
            .get("prototypeInteractions")
            .unwrap()
            .items()
            .len(),
        2
    );

    let missing = "9:9999";
    for bad in [
        serde_json::json!({ "op": "set_reactions", "target": sa, "reactions": [
            { "trigger": { "type": "on_click" }, "actions": [{ "type": "navigate", "to": missing }] }] }),
        serde_json::json!({ "op": "set_reactions", "target": sa, "reactions": [
            { "trigger": { "type": "on_click" }, "actions": [{ "type": "back" }], "transition": "teleport" }] }),
        serde_json::json!({ "op": "set_scroll_behavior", "target": sa, "behavior": "floaty" }),
    ] {
        assert!(f.json(bad.clone()).is_err(), "{bad}");
    }
    // A flow cannot start inside a frame.
    let inner = f
        .json(
            serde_json::json!({ "op": "create_shape", "kind": "FRAME", "parent": sa,
        "x": 0, "y": 0, "width": 10, "height": 10 }),
        )
        .unwrap()[0]
        .to_string();
    assert!(
        f.json(serde_json::json!({ "op": "set_flow_start", "frame": inner, "name": "x" }))
            .is_err()
    );
}

#[test]
fn overlay_settings_preserve_manual_coordinates_and_reject_invalid_edits() {
    let mut f = Fx::new();
    let (source, frame) = (f.frame(0.0), f.frame(300.0));
    let target = frame.to_string();
    let source_id = source.to_string();
    let coordinates = serde_json::json!({ "x": 12, "y": -8 });
    f.json(
        serde_json::json!({"op": "patch_raw", "target": target, "set": {
            "overlayPositionType": "MANUAL", "overlayRelativePosition": coordinates
        }}),
    )
    .unwrap();
    f.json(
        serde_json::json!({"op": "set_reactions", "target": source_id, "reactions": [
            {"trigger": {"type": "on_click"}, "actions": [{"type": "overlay", "to": target}]}
        ]}),
    )
    .unwrap();
    let index = f.data(source).get("prototypeInteractions").unwrap().items();
    let mut interactions = serde_json::to_value(index).unwrap();
    interactions[0]["actions"][0]["overlayRelativePosition"] = coordinates;
    f.json(
        serde_json::json!({"op": "patch_raw", "target": source_id, "set": {
            "prototypeInteractions": interactions
        }}),
    )
    .unwrap();
    let before = f.data(source).get("prototypeInteractions").unwrap().clone();
    f.json(serde_json::json!({"op": "set_overlay_settings", "target": target, "position": "bottom_right"}))
        .unwrap();
    f.json(serde_json::json!({"op": "set_overlay_settings", "target": target, "close_on_click_outside": true}))
        .unwrap();
    assert_eq!(
        f.data(frame).text("overlayPositionType"),
        Some("BOTTOM_RIGHT")
    );
    assert_eq!(
        f.data(frame).text("overlayBackgroundInteraction"),
        Some("CLOSE_ON_CLICK_OUTSIDE")
    );
    assert_eq!(
        f.data(frame)
            .get("overlayRelativePosition")
            .unwrap()
            .num("y"),
        Some(-8.0)
    );
    assert_eq!(f.data(source).get("prototypeInteractions"), Some(&before));

    let before = f.doc.to_bytes().unwrap();
    for bad in [
        serde_json::json!({"op": "set_overlay_settings", "target": target, "position": "middle_left", "close_on_click_outside": false}),
        serde_json::json!({"op": "set_overlay_settings", "target": f.page.to_string(), "position": "center"}),
    ] {
        assert!(f.json(bad).is_err());
    }
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

#[test]
fn stored_reactions_read_back_as_the_specs_that_wrote_them() {
    use figstudio_fig::edit::{Action, ReactionSpec, Trigger, reactions_of};
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let specs = vec![
        ReactionSpec {
            trigger: Trigger::OnClick,
            actions: vec![Action::Navigate {
                to: b,
                transition: None,
            }],
            transition: Some("smart_animate".into()),
            duration: Some(0.3),
            easing: Some("ease_out".into()),
        },
        ReactionSpec {
            trigger: Trigger::AfterTimeout { ms: 1500.0 },
            actions: vec![Action::Back],
            transition: Some("instant".into()),
            duration: None,
            easing: None,
        },
    ];
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: specs.clone(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let read = reactions_of(&f.doc, a).expect("readable");
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].actions, specs[0].actions);
    assert_eq!(read[0].transition.as_deref(), Some("smart_animate"));
    assert!((read[0].duration.unwrap() - 0.3).abs() < 1e-6);
    assert_eq!(read[0].easing.as_deref(), Some("ease_out"));
    assert!(matches!(read[1].trigger, Trigger::AfterTimeout { ms } if (ms - 1500.0).abs() < 1e-3));
    assert_eq!(read[1].actions, vec![Action::Back]);
}

#[test]
fn reactions_hold_several_actions_and_set_variables_round_trip() {
    use figstudio_fig::edit::{Action, ReactionSpec, Trigger, VarValue, reactions_of};
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let specs = vec![ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![
            Action::SetVariable {
                variable: show,
                value: VarValue::Bool(true),
            },
            Action::Navigate {
                to: b,
                transition: None,
            },
        ],
        transition: Some("instant".into()),
        duration: None,
        easing: None,
    }];
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: specs.clone(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(reactions_of(&f.doc, a), Some(specs));
    let stored = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .get("actions")
        .unwrap()
        .items();
    assert_eq!(stored[0].text("connectionType"), Some("SET_VARIABLE"));
    assert_eq!(
        stored[0]
            .path(&["targetVariable", "id", "guid"])
            .and_then(Val::as_guid),
        Some(show)
    );
    assert_eq!(
        stored[0]
            .path(&["targetVariableData", "value"])
            .and_then(|v| v.flag("boolValue")),
        Some(true)
    );
    assert_eq!(stored[1].text("navigationType"), Some("NAVIGATE"));
}

#[test]
fn set_variable_mode_actions_round_trip_save_reopen_and_undo() {
    use figstudio_fig::edit::{Action, ReactionSpec, Trigger, reactions_of};
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let ids = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Theme", "modes": ["Light", "Dark"] }))
        .unwrap();
    let (set, dark) = (ids[0], ids[2]);
    let specs = vec![ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![
            Action::SetVariableMode {
                collection: set,
                mode: dark,
            },
            Action::Navigate {
                to: b,
                transition: None,
            },
        ],
        transition: Some("instant".into()),
        duration: None,
        easing: None,
    }];
    let before = f.doc.to_bytes().unwrap();
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: specs.clone(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(reactions_of(&f.doc, a), Some(specs.clone()));
    let stored = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .get("actions")
        .unwrap()
        .items();
    assert_eq!(stored[0].text("connectionType"), Some("SET_VARIABLE_MODE"));
    assert_eq!(
        stored[0]
            .path(&["targetVariableSetID", "guid"])
            .and_then(Val::as_guid),
        Some(set)
    );
    assert_eq!(
        stored[0].get("targetVariableModeID").and_then(Val::as_guid),
        Some(dark)
    );
    let saved = f.doc.to_bytes().unwrap();
    let reopened = Document::from_bytes(&saved).unwrap();
    assert_eq!(reactions_of(&reopened, a), Some(specs));
    f.h.undo(&mut f.doc).unwrap();
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

#[test]
fn set_variable_mode_actions_refuse_a_mode_outside_its_collection() {
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let theme = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Theme", "modes": ["Light"] }))
        .unwrap()[0];
    let other = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Size", "modes": ["Small"] }))
        .unwrap();
    let (size_mode, size) = (other[1], other[0]);
    let before = f.doc.to_bytes().unwrap();
    let set_reaction = |action: serde_json::Value| {
        serde_json::json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [
            { "trigger": { "type": "on_click" }, "actions": [action] }] })
    };
    let bad = [
        // a frame is not a variable collection
        set_reaction(
            serde_json::json!({ "type": "set_variable_mode", "collection": b.to_string(), "mode": size_mode.to_string() }),
        ),
        // no such collection
        set_reaction(
            serde_json::json!({ "type": "set_variable_mode", "collection": "999:999", "mode": size_mode.to_string() }),
        ),
        // a mode of another collection
        set_reaction(
            serde_json::json!({ "type": "set_variable_mode", "collection": theme.to_string(), "mode": size_mode.to_string() }),
        ),
        // the collection's own id is not one of its modes
        set_reaction(
            serde_json::json!({ "type": "set_variable_mode", "collection": size.to_string(), "mode": size.to_string() }),
        ),
    ];
    for op in bad {
        assert!(f.json(op).is_err());
        assert_eq!(f.doc.to_bytes().unwrap(), before);
    }
}

#[test]
fn set_variable_actions_refuse_what_is_not_a_literal_of_a_variable() {
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let before = f.doc.to_bytes().unwrap();
    let set_reaction = |action: serde_json::Value| {
        serde_json::json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [
            { "trigger": { "type": "on_click" }, "actions": [action] }] })
    };
    let bad = [
        // a frame is not a variable
        set_reaction(
            serde_json::json!({ "type": "set_variable", "variable": b.to_string(), "value": { "bool": true } }),
        ),
        // no such variable
        set_reaction(
            serde_json::json!({ "type": "set_variable", "variable": "999:999", "value": { "bool": true } }),
        ),
        // a number does not fit a bool variable
        set_reaction(
            serde_json::json!({ "type": "set_variable", "variable": show.to_string(), "value": { "number": 1.0 } }),
        ),
        // an alias is not a literal
        set_reaction(
            serde_json::json!({ "type": "set_variable", "variable": show.to_string(), "value": { "alias": show.to_string() } }),
        ),
        // a reaction needs an action
        serde_json::json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [
            { "trigger": { "type": "on_click" }, "actions": [] }] }),
    ];
    for op in bad {
        assert!(f.json(op).is_err());
    }
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

#[test]
fn conditional_actions_are_kept_read_only() {
    use figstudio_fig::edit::{Txn, reactions_of};
    use figstudio_fig::intern;
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    f.json(serde_json::json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [
        { "trigger": { "type": "on_click" }, "actions": [{ "type": "navigate", "to": b.to_string() }] }] }))
    .unwrap();
    // A conditional has no spec, so the reaction is listed as read-only and not rewritten.
    let mut reaction = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .clone()
        .into_owned();
    let mut action = reaction.get("actions").unwrap().items()[0]
        .clone()
        .into_owned();
    action.set("connectionType", Val::Enum(intern("CONDITIONAL")));
    reaction.set("actions", Val::Arr(vec![action]));
    let mut txn = Txn::new("conditional");
    txn.set_field(a, "prototypeInteractions", Val::Arr(vec![reaction]));
    f.h.execute(&mut f.doc, txn).unwrap();
    assert!(reactions_of(&f.doc, a).is_none());
}

#[test]
fn conditional_actions_round_trip_as_specs() {
    use figstudio_fig::edit::{Action, Comparison, ReactionSpec, Trigger, VarValue, reactions_of};
    let mut f = Fx::new();
    let (a, b, c) = (f.frame(0.0), f.frame(300.0), f.frame(600.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let conditional = |comparison: Comparison, otherwise: Vec<Action>| ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![Action::Conditional {
            condition: Condition::Compare {
                variable: show,
                comparison,
                value: VarValue::Bool(true),
            },
            then: vec![Action::Navigate {
                to: b,
                transition: None,
            }],
            otherwise,
        }],
        transition: Some("instant".into()),
        duration: None,
        easing: None,
    };
    let specs = vec![
        conditional(
            Comparison::Equals,
            vec![Action::Navigate {
                to: c,
                transition: None,
            }],
        ),
        conditional(Comparison::NotEquals, Vec::new()),
    ];
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: specs.clone(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(reactions_of(&f.doc, a), Some(specs));
    let stored = f.data(a).get("prototypeInteractions").unwrap().items();
    let first = stored[0].get("actions").unwrap().items()[0]
        .clone()
        .into_owned();
    assert_eq!(first.text("connectionType"), Some("CONDITIONAL"));
    let branches = first.get("conditionalActions").unwrap().items();
    assert_eq!(branches.len(), 2);
    assert_eq!(
        branches[0]
            .path(&["condition", "value", "expressionValue"])
            .and_then(|e| e.text("expressionFunction")),
        Some("EQUALS")
    );
    assert!(branches[1].get("condition").is_none());
}

#[test]
fn conditional_actions_refuse_a_variable_or_literal_that_does_not_fit() {
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let before = f.doc.to_bytes().unwrap();
    let conditional = |variable: &str, value: serde_json::Value| {
        serde_json::json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [
            { "trigger": { "type": "on_click" }, "actions": [{
                "type": "conditional", "variable": variable, "comparison": "equals", "value": value,
                "then": [{ "type": "navigate", "to": b.to_string() }] }] }] })
    };
    let bad = [
        // no such variable
        conditional("999:999", serde_json::json!({ "bool": true })),
        // a frame is not a variable
        conditional(&b.to_string(), serde_json::json!({ "bool": true })),
        // a number does not fit a bool variable
        conditional(&show.to_string(), serde_json::json!({ "number": 1.0 })),
        // an alias is not a literal
        conditional(
            &show.to_string(),
            serde_json::json!({ "alias": show.to_string() }),
        ),
    ];
    for op in bad {
        assert!(f.json(op).is_err());
    }
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

#[test]
fn a_conditional_is_written_back_unchanged_when_another_action_is_edited() {
    use figstudio_fig::edit::{Action, Comparison, ReactionSpec, Trigger, VarValue, reactions_of};
    let mut f = Fx::new();
    let (a, b, c) = (f.frame(0.0), f.frame(300.0), f.frame(600.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let reaction = |hover: Action| {
        vec![
            ReactionSpec {
                trigger: Trigger::OnClick,
                actions: vec![Action::Conditional {
                    condition: Condition::Compare {
                        variable: show,
                        comparison: Comparison::Equals,
                        value: VarValue::Bool(true),
                    },
                    then: vec![Action::Navigate {
                        to: b,
                        transition: None,
                    }],
                    otherwise: Vec::new(),
                }],
                transition: None,
                duration: None,
                easing: None,
            },
            ReactionSpec {
                trigger: Trigger::OnHover,
                actions: vec![hover],
                transition: None,
                duration: None,
                easing: None,
            },
        ]
    };
    let write = |f: &mut Fx, specs: Vec<ReactionSpec>| {
        execute_edit_ops(
            &mut f.doc,
            &mut f.h,
            &[EditOp::SetReactions {
                target: a,
                reactions: specs,
            }],
            None,
            None,
            false,
        )
        .unwrap();
    };
    write(
        &mut f,
        reaction(Action::Navigate {
            to: b,
            transition: None,
        }),
    );
    let before = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .clone()
        .into_owned();
    write(
        &mut f,
        reaction(Action::Navigate {
            to: c,
            transition: None,
        }),
    );
    assert!(reactions_of(&f.doc, a).is_some());
    let after = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .clone()
        .into_owned();
    assert_eq!(after, before);
}

#[test]
fn an_imported_conditional_the_writer_would_not_reproduce_stays_read_only() {
    use figstudio_fig::edit::{
        Action, Comparison, ReactionSpec, Trigger, Txn, VarValue, reactions_of,
    };
    use figstudio_fig::intern;
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let specs = vec![ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![Action::Conditional {
            condition: Condition::Compare {
                variable: show,
                comparison: Comparison::Equals,
                value: VarValue::Bool(true),
            },
            then: vec![Action::Navigate {
                to: b,
                transition: None,
            }],
            otherwise: Vec::new(),
        }],
        transition: None,
        duration: None,
        easing: None,
    }];
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: specs,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert!(reactions_of(&f.doc, a).is_some());
    // A field the writer does not write: the stored conditional is not what a spec would give.
    let mut reaction = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .clone()
        .into_owned();
    let mut action = reaction.get("actions").unwrap().items()[0]
        .clone()
        .into_owned();
    action.set("transitionResetScrollPosition", Val::Bool(true));
    action.set("connectionType", Val::Enum(intern("CONDITIONAL")));
    reaction.set("actions", Val::Arr(vec![action]));
    let mut txn = Txn::new("imported conditional");
    txn.set_field(a, "prototypeInteractions", Val::Arr(vec![reaction]));
    f.h.execute(&mut f.doc, txn).unwrap();
    assert!(reactions_of(&f.doc, a).is_none());
}

#[test]
fn a_reaction_written_with_the_old_single_action_field_still_reads() {
    // Clients written before reactions took several actions send `action`, not `actions`.
    let old: figstudio_fig::edit::ReactionSpec = serde_json::from_value(serde_json::json!({
        "trigger": { "type": "on_click" },
        "action": { "type": "back" }
    }))
    .expect("the old single-action form is accepted");
    let new: figstudio_fig::edit::ReactionSpec = serde_json::from_value(serde_json::json!({
        "trigger": { "type": "on_click" },
        "actions": [{ "type": "back" }]
    }))
    .unwrap();
    assert_eq!(old, new);
}

#[test]
fn every_number_comparison_round_trips_saves_reopens_and_undoes() {
    use figstudio_fig::edit::{Action, Comparison, ReactionSpec, Trigger, VarValue, reactions_of};
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let count = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "count", "kind": "number", "value": { "number": 1.0 } }))
        .unwrap()[0];
    let before = f.doc.to_bytes().unwrap();
    let operators = [
        (Comparison::Equals, "EQUALS"),
        (Comparison::NotEquals, "NOT_EQUAL"),
        (Comparison::LessThan, "LESS_THAN"),
        (Comparison::LessOrEqual, "LESS_THAN_OR_EQUAL"),
        (Comparison::GreaterThan, "GREATER_THAN"),
        (Comparison::GreaterOrEqual, "GREATER_THAN_OR_EQUAL"),
    ];
    for (comparison, function) in operators {
        let spec = ReactionSpec {
            trigger: Trigger::OnClick,
            actions: vec![Action::Conditional {
                condition: Condition::Compare {
                    variable: count,
                    comparison,
                    value: VarValue::Number(2.0),
                },
                then: vec![Action::Navigate {
                    to: b,
                    transition: None,
                }],
                otherwise: Vec::new(),
            }],
            transition: Some("instant".into()),
            duration: None,
            easing: None,
        };
        execute_edit_ops(
            &mut f.doc,
            &mut f.h,
            &[EditOp::SetReactions {
                target: a,
                reactions: vec![spec.clone()],
            }],
            None,
            None,
            false,
        )
        .unwrap();
        let stored = f.data(a).get("prototypeInteractions").unwrap().items()[0]
            .get("actions")
            .unwrap()
            .items()[0]
            .clone()
            .into_owned();
        let branch = stored.get("conditionalActions").unwrap().items()[0].clone();
        assert_eq!(
            branch
                .path(&["condition", "value", "expressionValue"])
                .and_then(|e| e.text("expressionFunction")),
            Some(function),
            "{comparison:?} is stored as {function}"
        );
        assert_eq!(reactions_of(&f.doc, a), Some(vec![spec.clone()]));
        let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
        assert_eq!(
            reactions_of(&reopened, a),
            Some(vec![spec]),
            "{comparison:?} after reopen"
        );
        f.h.undo(&mut f.doc).unwrap();
        assert_eq!(f.doc.to_bytes().unwrap(), before, "{comparison:?} undone");
    }
}

#[test]
fn an_ordering_comparison_is_refused_for_a_value_that_is_not_a_number() {
    use figstudio_fig::edit::{Action, Comparison, ReactionSpec, Trigger, VarValue};
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let before = f.doc.to_bytes().unwrap();
    let spec = ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![Action::Conditional {
            condition: Condition::Compare {
                variable: show,
                comparison: Comparison::GreaterThan,
                value: VarValue::Bool(true),
            },
            then: vec![Action::Navigate {
                to: b,
                transition: None,
            }],
            otherwise: Vec::new(),
        }],
        transition: None,
        duration: None,
        easing: None,
    };
    let refused = execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: vec![spec],
        }],
        None,
        None,
        false,
    );
    assert!(
        refused.is_err(),
        "an ordering comparison of a bool is refused"
    );
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

#[test]
fn an_action_with_its_own_transition_round_trips_saves_reopens_and_undoes() {
    use figstudio_fig::edit::{Action, ReactionSpec, TransitionSpec, Trigger, reactions_of};
    let mut f = Fx::new();
    let (a, b, c) = (f.frame(0.0), f.frame(300.0), f.frame(600.0));
    let own = TransitionSpec {
        transition: Some("push_from_right".into()),
        duration: Some(0.5),
        easing: Some("ease_out".into()),
    };
    let specs = vec![ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![
            Action::Navigate {
                to: b,
                transition: None,
            },
            Action::Overlay {
                to: c,
                transition: Some(own),
            },
        ],
        transition: Some("dissolve".into()),
        duration: None,
        easing: None,
    }];
    let before = f.doc.to_bytes().unwrap();
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: specs.clone(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let stored = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .get("actions")
        .unwrap()
        .items();
    assert_eq!(stored[0].text("transitionType"), Some("DISSOLVE"));
    assert_eq!(stored[1].text("transitionType"), Some("PUSH_FROM_RIGHT"));
    assert_eq!(stored[1].text("easingType"), Some("OUT_CUBIC"));
    assert_eq!(reactions_of(&f.doc, a), Some(specs.clone()));
    let saved = f.doc.to_bytes().unwrap();
    let reopened = Document::from_bytes(&saved).unwrap();
    assert_eq!(reactions_of(&reopened, a), Some(specs));
    f.h.undo(&mut f.doc).unwrap();
    assert_eq!(f.doc.to_bytes().unwrap(), before);
}

#[test]
fn an_override_equal_to_the_reactions_reads_back_without_one() {
    use figstudio_fig::edit::{Action, ReactionSpec, TransitionSpec, Trigger, reactions_of};
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let same = TransitionSpec {
        transition: Some("dissolve".into()),
        duration: None,
        easing: None,
    };
    let written = vec![ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![
            Action::Navigate {
                to: b,
                transition: Some(same),
            },
            Action::Back,
        ],
        transition: Some("dissolve".into()),
        duration: None,
        easing: None,
    }];
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions {
            target: a,
            reactions: written,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let read = reactions_of(&f.doc, a).expect("readable");
    assert_eq!(
        read[0].actions,
        vec![
            Action::Navigate {
                to: b,
                transition: None
            },
            Action::Back
        ]
    );
}

#[test]
fn a_non_navigation_action_with_another_transition_is_read_only() {
    use figstudio_fig::edit::reactions_of;
    use serde_json::json;
    let mut f = Fx::new();
    let a = f.frame(0.0);
    let reaction = |second: &str| {
        json!({"op":"patch_raw", "target": a.to_string(), "set":{"prototypeInteractions":[{
            "event":{"interactionType":"ON_CLICK"},
            "actions":[
                {"connectionType":"URL","connectionURL":"https://example.com/a","transitionType":"DISSOLVE"},
                {"connectionType":"URL","connectionURL":"https://example.com/b","transitionType":second}
            ],
            "isDeleted":false,"stateManagementVersion":1
        }]}})
    };
    f.json(reaction("DISSOLVE")).unwrap();
    assert!(reactions_of(&f.doc, a).is_some());
    f.json(reaction("INSTANT_TRANSITION")).unwrap();
    assert!(reactions_of(&f.doc, a).is_none());
}

fn condition_reaction(to: Guid, condition: Condition) -> ReactionSpec {
    ReactionSpec {
        trigger: Trigger::OnClick,
        actions: vec![Action::Conditional {
            condition,
            then: vec![Action::Navigate {
                to,
                transition: None,
            }],
            otherwise: Vec::new(),
        }],
        transition: Some("instant".into()),
        duration: None,
        easing: None,
    }
}

fn set_reactions(f: &mut Fx, target: Guid, reactions: Vec<ReactionSpec>) -> Result<(), String> {
    execute_edit_ops(
        &mut f.doc,
        &mut f.h,
        &[EditOp::SetReactions { target, reactions }],
        None,
        None,
        false,
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

#[test]
fn and_or_not_conditions_round_trip_save_reopen_and_undo() {
    use figstudio_fig::edit::{Comparison, reactions_of};
    use serde_json::json;
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let count = f
        .json(json!({ "op": "create_variable", "collection": set.to_string(), "name": "count", "kind": "number", "value": { "number": 1.0 } }))
        .unwrap()[0];
    let is_shown = Condition::Compare {
        variable: show,
        comparison: Comparison::Equals,
        value: VarValue::Bool(true),
    };
    let few = Condition::Compare {
        variable: count,
        comparison: Comparison::LessThan,
        value: VarValue::Number(2.0),
    };
    let many = Condition::Compare {
        variable: count,
        comparison: Comparison::GreaterOrEqual,
        value: VarValue::Number(5.0),
    };
    // A nested mix, four levels deep: AND(show, OR(few, NOT(many))).
    let nested = Condition::And {
        and: vec![
            is_shown.clone(),
            Condition::Or {
                or: vec![
                    few,
                    Condition::Not {
                        not: Box::new(many),
                    },
                ],
            },
        ],
    };
    let before = f.doc.to_bytes().unwrap();
    for (condition, function) in [
        (
            Condition::And {
                and: vec![is_shown.clone(), is_shown.clone()],
            },
            "AND",
        ),
        (
            Condition::Or {
                or: vec![is_shown.clone(), is_shown.clone()],
            },
            "OR",
        ),
        (
            Condition::Not {
                not: Box::new(is_shown.clone()),
            },
            "NOT",
        ),
        (nested, "AND"),
    ] {
        let spec = condition_reaction(b, condition);
        set_reactions(&mut f, a, vec![spec.clone()]).unwrap();
        let stored = &f.data(a).get("prototypeInteractions").unwrap().items()[0]
            .get("actions")
            .unwrap()
            .items()[0];
        let branches = stored.get("conditionalActions").unwrap().items();
        assert_eq!(branches.len(), 2, "Figma writes an explicit Else branch");
        assert!(branches[1].get("actions").unwrap().items().is_empty());
        let expression = branches[0]
            .path(&["condition", "value", "expressionValue"])
            .unwrap();
        assert_eq!(expression.text("expressionFunction"), Some(function));
        let lhs = expression.get("expressionArguments").unwrap().items()[0]
            .path(&["value", "expressionValue", "expressionArguments"])
            .unwrap()
            .items()
            .first()
            .unwrap();
        assert_eq!(lhs.text("dataType"), Some("ALIAS"));
        assert_eq!(lhs.text("resolvedDataType"), Some("BOOLEAN"));
        assert_eq!(reactions_of(&f.doc, a), Some(vec![spec.clone()]));
        let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
        assert_eq!(reactions_of(&reopened, a), Some(vec![spec]));
        f.h.undo(&mut f.doc).unwrap();
        assert_eq!(f.doc.to_bytes().unwrap(), before, "{function} undoes");
    }
}

#[test]
fn a_floating_point_color_action_in_a_compound_condition_remains_editable_after_save() {
    use figstudio_fig::edit::{Comparison, reactions_of};
    use serde_json::json;

    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let collection = f
        .json(json!({"op":"create_variable_collection","name":"Flow","modes":["Default"]}))
        .unwrap()[0];
    let number = f
        .json(json!({"op":"create_variable","collection":collection.to_string(),"name":"Count","kind":"number","value":{"number":1.0}}))
        .unwrap()[0];
    let color = f
        .json(json!({"op":"create_variable","collection":collection.to_string(),"name":"Color","kind":"color","value":{"color":"#000000FF"}}))
        .unwrap()[0];
    let comparison = |comparison, value| Condition::Compare {
        variable: number,
        comparison,
        value: VarValue::Number(value),
    };
    let spec = ReactionSpec {
        actions: vec![Action::Conditional {
            condition: Condition::And {
                and: vec![
                    comparison(Comparison::GreaterOrEqual, 0.0),
                    comparison(Comparison::LessOrEqual, 2.0),
                ],
            },
            then: vec![Action::SetVariable {
                variable: color,
                value: VarValue::Color("#FFAA00FF".into()),
            }],
            otherwise: Vec::new(),
        }],
        ..condition_reaction(b, comparison(Comparison::Equals, 1.0))
    };
    set_reactions(&mut f, a, vec![spec.clone()]).unwrap();
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert_eq!(reactions_of(&reopened, a), Some(vec![spec]));
}

#[test]
fn a_combinator_with_too_few_conditions_or_nesting_too_deep_is_refused_and_writes_nothing() {
    use figstudio_fig::edit::Comparison;
    use serde_json::json;
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let leaf = Condition::Compare {
        variable: show,
        comparison: Comparison::Equals,
        value: VarValue::Bool(true),
    };
    let before = f.doc.to_bytes().unwrap();
    let refused = [
        Condition::And {
            and: vec![leaf.clone()],
        },
        Condition::Or { or: Vec::new() },
        // Five levels: a `not` chain of four over the comparison.
        Condition::Not {
            not: Box::new(Condition::Not {
                not: Box::new(Condition::Not {
                    not: Box::new(Condition::Not {
                        not: Box::new(leaf.clone()),
                    }),
                }),
            }),
        },
    ];
    for condition in refused {
        assert!(set_reactions(&mut f, a, vec![condition_reaction(b, condition)]).is_err());
        assert_eq!(f.doc.to_bytes().unwrap(), before);
    }
}

#[test]
fn a_stored_condition_nested_far_past_the_limit_is_read_only_on_a_small_stack() {
    use figstudio_fig::edit::{Comparison, Txn, reactions_of};
    use figstudio_fig::{Obj, intern};
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(serde_json::json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(serde_json::json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    let leaf = Condition::Compare {
        variable: show,
        comparison: Comparison::Equals,
        value: VarValue::Bool(true),
    };
    set_reactions(&mut f, a, vec![condition_reaction(b, leaf)]).unwrap();
    // Wrap the stored comparison in 200 `not`s and store the result directly.
    let reaction = f.data(a).get("prototypeInteractions").unwrap().items()[0]
        .clone()
        .into_owned();
    let mut action = reaction.get("actions").unwrap().items()[0]
        .clone()
        .into_owned();
    let mut branch = action.get("conditionalActions").unwrap().items()[0]
        .clone()
        .into_owned();
    let mut condition = branch.get("condition").unwrap().clone().into_owned();
    for _ in 0..200 {
        let expression = Obj::from([
            ("expressionFunction", Val::Enum(intern("NOT"))),
            ("expressionArguments", Val::Arr(vec![condition])),
        ]);
        condition = Val::Obj(Obj::from([
            (
                "value",
                Val::Obj(Obj::from([("expressionValue", Val::Obj(expression))])),
            ),
            ("dataType", Val::Enum(intern("EXPRESSION"))),
            ("resolvedDataType", Val::Enum(intern("BOOLEAN"))),
        ]));
    }
    branch.set("condition", condition);
    action.set("conditionalActions", Val::Arr(vec![branch]));
    let mut reaction = reaction;
    reaction.set("actions", Val::Arr(vec![action]));
    let mut txn = Txn::new("deep condition");
    txn.set_field(a, "prototypeInteractions", Val::Arr(vec![reaction]));
    f.h.execute(&mut f.doc, txn).unwrap();
    // Read on a 128 KiB stack: the read stops at the nesting limit, not at the file's depth.
    let doc = f.doc;
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || assert!(reactions_of(&doc, a).is_none()))
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_combined_condition_is_written_from_json_as_well() {
    use figstudio_fig::edit::reactions_of;
    use serde_json::json;
    let mut f = Fx::new();
    let (a, b) = (f.frame(0.0), f.frame(300.0));
    let set = f
        .json(json!({ "op": "create_variable_collection", "name": "Flow", "modes": ["Default"] }))
        .unwrap()[0];
    let show = f
        .json(json!({ "op": "create_variable", "collection": set.to_string(), "name": "show", "kind": "bool", "value": { "bool": false } }))
        .unwrap()[0];
    f.json(
        json!({ "op": "set_reactions", "target": a.to_string(), "reactions": [{
        "trigger": { "type": "on_click" },
        "actions": [{ "type": "conditional",
            "or": [
                { "variable": show.to_string(), "comparison": "equals", "value": { "bool": true } },
                { "not": { "variable": show.to_string(), "comparison": "equals", "value": { "bool": true } } }
            ],
            "then": [{ "type": "navigate", "to": b.to_string() }] }] }] }),
    )
    .unwrap();
    let read = reactions_of(&f.doc, a).expect("readable");
    assert!(matches!(
        read[0].actions.as_slice(),
        [Action::Conditional {
            condition: Condition::Or { .. },
            ..
        }]
    ));
}
