//! Keyframes of an existing motion track (`KEYFRAME_TRACK`): set (insert or update) and delete,
//! addressed by track and time.
//!
//! A track's keyframes are `KEYFRAME` children, ordered by `parentIndex.position`, each with
//! `timelinePosition` (µs; absent means 0), `keyframeValue` and `easingData`. A new track is
//! made by [`create_track`], which binds it to the layer the way the fixtures' manual tracks are
//! bound.

use crate::edit::{GuidAlloc, Txn, fractional};
use crate::{Document, FigError, Guid, Node, Obj, Val, intern};

/// The FLOAT properties a new track can drive: the ones `motion.fig` keys and the player plays.
/// Rotation is left out because its base value is not the layer's transform (a frame with an
/// identity transform keys from -2.76 rad), and no fixture keys height or shear.
pub const MOTION_TRACK_PROPERTIES: [&str; 6] = [
    "OPACITY",
    "WIDTH",
    "MOTION_TRANSLATION_X",
    "MOTION_TRANSLATION_Y",
    "MOTION_SCALE_X",
    "MOTION_SCALE_Y",
];

/// Sets the keyframe of `track` at `time_us`: updates its value (and easing, when given), or
/// inserts one there, which needs `easing`. Returns the new keyframe's id when one is inserted.
pub fn set(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    track: Guid,
    time_us: i64,
    value: f64,
    easing: Option<[f64; 4]>,
) -> Result<Option<Guid>, FigError> {
    if time_us < 0 {
        return Err(FigError::malformed("a keyframe time must not be negative"));
    }
    finite(value, "value")?;
    if let Some(handles) = easing {
        handles
            .iter()
            .try_for_each(|h| finite(*h, "easing handle"))?;
    }
    let frames = keyframes_by_time(doc, track)?;
    check_track_type(track, &frames, "FLOAT")?;
    check_bound_type(doc, track, "FLOAT")?;

    if let Some((_, keyframe)) = frames.iter().find(|(t, _)| *t == time_us) {
        let mut stored = keyframe
            .data
            .get("keyframeValue")
            .cloned()
            .ok_or_else(|| FigError::malformed(format!("{} has no keyframe value", keyframe.id)))?
            .into_owned();
        let float_value = stored
            .get_mut("value")
            .and_then(|value| value.get_mut("floatValue"))
            .ok_or_else(|| {
                FigError::malformed(format!("{} has no FLOAT keyframe value", keyframe.id))
            })?;
        *float_value = Val::Float(value);
        txn.set_field(keyframe.id, "keyframeValue", stored);
        if let Some(handles) = easing {
            txn.set_field(keyframe.id, "easingData", easing_data(handles));
        }
        return Ok(None);
    }

    let handles = easing.ok_or_else(|| FigError::malformed("a new keyframe needs an easing"))?;
    let prev = frames
        .iter()
        .rev()
        .find(|(t, _)| *t < time_us)
        .map(|(_, k)| k.position.as_str());
    let next = frames
        .iter()
        .find(|(t, _)| *t > time_us)
        .map(|(_, k)| k.position.as_str());
    let id = alloc.next_guid();
    let mut obj = Obj::new();
    obj.insert("type", Val::Enum(intern("KEYFRAME")));
    obj.insert("name", Val::Str("Keyframe".into()));
    obj.insert("phase", Val::Enum(intern("CREATED")));
    obj.insert("visible", Val::Bool(true));
    obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", track.to_val()),
            ("position", Val::Str(fractional::between(prev, next))),
        ])),
    );
    obj.insert("timelinePosition", Val::Int(time_us));
    obj.insert("keyframeValue", float_value(value));
    obj.insert("easingData", easing_data(handles));
    txn.create_node(id, Val::Obj(obj));
    Ok(Some(id))
}

/// Updates the point of the existing keyframe of a `VECTOR` track at `time_us`; every other
/// field of the keyframe is kept. Does not insert; see [`insert_vector`].
pub fn set_vector(
    doc: &Document,
    txn: &mut Txn,
    track: Guid,
    time_us: i64,
    x: f64,
    y: f64,
) -> Result<(), FigError> {
    finite(x, "value")?;
    finite(y, "value")?;
    let frames = keyframes_by_time(doc, track)?;
    check_track_type(track, &frames, "VECTOR")?;
    check_bound_type(doc, track, "VECTOR")?;
    let (_, keyframe) = frames
        .iter()
        .find(|(t, _)| *t == time_us)
        .ok_or_else(|| FigError::malformed(format!("{track} has no keyframe at {time_us} µs")))?;
    let mut stored = keyframe
        .data
        .get("keyframeValue")
        .cloned()
        .ok_or_else(|| FigError::malformed(format!("{} has no keyframe value", keyframe.id)))?
        .into_owned();
    let point = stored
        .get_mut("value")
        .and_then(|value| value.get_mut("vectorValue"))
        .ok_or_else(|| {
            FigError::malformed(format!("{} has no VECTOR keyframe value", keyframe.id))
        })?;
    for (axis, v) in [("x", x), ("y", y)] {
        *point
            .get_mut(axis)
            .ok_or_else(|| FigError::malformed(format!("{} has no point {axis}", keyframe.id)))? =
            Val::Float(v);
    }
    txn.set_field(keyframe.id, "keyframeValue", stored);
    Ok(())
}

/// Inserts a keyframe holding the point `(x, y)` into the `VECTOR` track `track` at `time_us`.
/// It copies the fields of its nearest neighbour (the one before, else the one after), so the
/// easing and structure match the track; `overrideKey` is left out because it names an instance
/// override, and a copy would share it. Refuses a time that already has a keyframe.
pub fn insert_vector(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    track: Guid,
    time_us: i64,
    x: f64,
    y: f64,
) -> Result<Guid, FigError> {
    if time_us < 0 {
        return Err(FigError::malformed("a keyframe time must not be negative"));
    }
    finite(x, "value")?;
    finite(y, "value")?;
    let frames = keyframes_by_time(doc, track)?;
    check_track_type(track, &frames, "VECTOR")?;
    check_bound_type(doc, track, "VECTOR")?;
    if frames.iter().any(|(t, _)| *t == time_us) {
        return Err(FigError::malformed(format!(
            "{track} already has a keyframe at {time_us} µs"
        )));
    }
    let prev = frames
        .iter()
        .rev()
        .find(|(t, _)| *t < time_us)
        .map(|(_, k)| *k);
    let next = frames.iter().find(|(t, _)| *t > time_us).map(|(_, k)| *k);
    let template = prev
        .or(next)
        .ok_or_else(|| FigError::malformed(format!("{track} has no keyframe to copy")))?;
    let mut data = template.data.clone().into_owned();
    if let Val::Obj(obj) = &mut data {
        obj.remove("overrideKey");
    }
    data.set("timelinePosition", Val::Int(time_us));
    data.set(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", track.to_val()),
            (
                "position",
                Val::Str(fractional::between(
                    prev.map(|k| k.position.as_str()),
                    next.map(|k| k.position.as_str()),
                )),
            ),
        ])),
    );
    data.set("keyframeValue", vector_value(x, y));
    let id = alloc.next_guid();
    txn.create_node(id, data);
    Ok(id)
}

/// Moves an existing keyframe in its track without changing its id or any fields other than
/// `timelinePosition` and sibling order. Refuses a time collision; works on a one-key track.
pub fn move_time(
    doc: &Document,
    txn: &mut Txn,
    track: Guid,
    time_us: i64,
    new_time_us: i64,
) -> Result<(), FigError> {
    if time_us < 0 || new_time_us < 0 {
        return Err(FigError::malformed("a keyframe time must not be negative"));
    }
    let frames = keyframes_by_time(doc, track)?;
    let value_type = frames
        .first()
        .and_then(|(_, key)| key.data.path(&["keyframeValue", "valueType"]))
        .and_then(Val::as_str)
        .filter(|kind| matches!(*kind, "FLOAT" | "VECTOR"))
        .ok_or_else(|| {
            FigError::malformed(format!("{track} has no supported keyframe value type"))
        })?;
    check_track_type(track, &frames, value_type)?;
    check_bound_type(doc, track, value_type)?;
    let (_, keyframe) = frames
        .iter()
        .find(|(t, _)| *t == time_us)
        .ok_or_else(|| FigError::malformed(format!("{track} has no keyframe at {time_us} µs")))?;
    if time_us == new_time_us {
        return Ok(());
    }
    if frames.iter().any(|(t, _)| *t == new_time_us) {
        return Err(FigError::malformed(format!(
            "{track} already has a keyframe at {new_time_us} µs"
        )));
    }
    let prev = frames
        .iter()
        .rev()
        .find(|(t, _)| *t < new_time_us)
        .map(|(_, k)| k.position.as_str());
    let next = frames
        .iter()
        .find(|(t, _)| *t > new_time_us)
        .map(|(_, k)| k.position.as_str());
    let parent_index = Val::Obj(Obj::from([
        ("guid", track.to_val()),
        ("position", Val::Str(fractional::between(prev, next))),
    ]));
    let mut set = Obj::new();
    set.insert("timelinePosition", Val::Int(new_time_us));
    set.insert("parentIndex", parent_index);
    txn.modify(keyframe.id, set, Vec::new());
    Ok(())
}

/// Deletes the keyframe of `track` at `time_us`. A track keeps at least one keyframe.
pub fn delete(doc: &Document, txn: &mut Txn, track: Guid, time_us: i64) -> Result<(), FigError> {
    let frames = keyframes_by_time(doc, track)?;
    let (_, keyframe) = frames
        .iter()
        .find(|(t, _)| *t == time_us)
        .ok_or_else(|| FigError::malformed(format!("{track} has no keyframe at {time_us} µs")))?;
    if frames.len() == 1 {
        return Err(FigError::malformed(format!(
            "{track} needs at least one keyframe"
        )));
    }
    txn.delete_node(keyframe.id);
    Ok(())
}

/// Adds a track that drives `property` of `layer`, with one keyframe at 0 µs holding the layer's
/// current value. The track sits last on the canvas that holds the file's tracks, and the layer
/// binds it under its `parameterConsumptionMap`. Returns the track's id and its keyframe's id.
/// Refuses a property outside [`MOTION_TRACK_PROPERTIES`], a property the layer already binds,
/// and a file without an unambiguous track canvas.
pub fn create_track(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    layer: Guid,
    property: &str,
) -> Result<[Guid; 2], FigError> {
    let node = doc
        .node(layer)
        .ok_or_else(|| FigError::malformed(format!("{layer} is not in the document")))?;
    if !MOTION_TRACK_PROPERTIES.contains(&property) {
        return Err(FigError::malformed(format!(
            "{property} is not a property a motion track can drive"
        )));
    }
    if bound_fields(&node.data).any(|field| field == property) {
        return Err(FigError::malformed(format!(
            "{layer} already binds {property}"
        )));
    }
    let start = starting_value(node, property).ok_or_else(|| {
        FigError::malformed(format!(
            "{layer} has no {property} value to start a track from"
        ))
    })?;
    let canvas = track_canvas(doc).ok_or_else(|| {
        FigError::malformed("the file has no keyframe track to place a new one by")
    })?;
    let last = doc
        .children(canvas)
        .iter()
        .filter_map(|c| doc.node(*c))
        .map(|c| c.position.as_str())
        .max();
    let position = fractional::between(last, None);

    let track = alloc.next_guid();
    let key = alloc.next_guid();
    let mut track_obj = Obj::new();
    track_obj.insert("phase", Val::Enum(intern("CREATED")));
    track_obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", canvas.to_val()),
            ("position", Val::Str(position.clone())),
        ])),
    );
    track_obj.insert("type", Val::Enum(intern("KEYFRAME_TRACK")));
    track_obj.insert("name", Val::Str("Keyframe Track".into()));
    track_obj.insert("visible", Val::Bool(true));
    txn.create_node(track, Val::Obj(track_obj));

    let mut key_obj = Obj::new();
    key_obj.insert("type", Val::Enum(intern("KEYFRAME")));
    key_obj.insert("name", Val::Str("Keyframe".into()));
    key_obj.insert("phase", Val::Enum(intern("CREATED")));
    key_obj.insert("visible", Val::Bool(true));
    key_obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", track.to_val()),
            ("position", Val::Str(fractional::between(None, None))),
        ])),
    );
    key_obj.insert("timelinePosition", Val::Int(0));
    key_obj.insert("keyframeValue", float_value(start));
    key_obj.insert("easingData", easing_data([0., 0., 1., 1.]));
    txn.create_node(key, Val::Obj(key_obj));

    let mut map = match node.data.get("parameterConsumptionMap") {
        Some(map) => map.clone().into_owned(),
        None => Val::Obj(Obj::new()),
    };
    if map.get("entries").is_none() {
        map.set("entries", Val::Arr(Vec::new()));
    }
    match map.get_mut("entries") {
        Some(Val::Arr(entries)) => entries.push(binding_entry(property, start, track)),
        _ => {
            return Err(FigError::malformed(format!(
                "{layer} has a malformed binding map"
            )));
        }
    }
    txn.set_field(layer, "parameterConsumptionMap", map);
    Ok([track, key])
}

/// The [`MOTION_TRACK_PROPERTIES`] that `layer` does not bind yet, for the Motion panel's picker.
/// Empty when the file has no unambiguous canvas to place a track on.
pub fn addable_motion_properties(doc: &Document, layer: Guid) -> Vec<&'static str> {
    let Some(node) = doc.node(layer) else {
        return Vec::new();
    };
    if track_canvas(doc).is_none() {
        return Vec::new();
    }
    let bound: Vec<&str> = bound_fields(&node.data).collect();
    MOTION_TRACK_PROPERTIES
        .into_iter()
        .filter(|property| !bound.contains(property))
        .collect()
}

/// Every field `data` binds through its `parameterConsumptionMap`, animated or not.
fn bound_fields(data: &Val) -> impl Iterator<Item = &str> {
    data.path(&["parameterConsumptionMap", "entries"])
        .map_or(&[][..], Val::items)
        .iter()
        .filter_map(|entry| entry.text("variableField"))
}

/// The value a new track of `property` starts at, in the units its keyframes store: opacity as
/// a percentage, width in px, translation as an offset (0) and scale as a multiplier (1), the
/// bases the fixtures' bindings use.
fn starting_value(node: &Node, property: &str) -> Option<f64> {
    Some(match property {
        "OPACITY" => f64::from(node.data.num("opacity").unwrap_or(1.0)) * 100.0,
        "WIDTH" => f64::from(node.data.get("size")?.num("x")?),
        "MOTION_TRANSLATION_X" | "MOTION_TRANSLATION_Y" => 0.0,
        "MOTION_SCALE_X" | "MOTION_SCALE_Y" => 1.0,
        _ => return None,
    })
}

/// The tracks' ancestor canvas, or the sole internal canvas when there are no tracks.
/// The motion fixtures keep manual and preset tracks on the internal canvas.
fn track_canvas(doc: &Document) -> Option<Guid> {
    doc.nodes
        .iter()
        .filter(|n| n.kind == "KEYFRAME_TRACK")
        .find_map(|track| {
            let mut current = track.parent?;
            for _ in 0..16 {
                let node = doc.node(current)?;
                if node.kind == "CANVAS" {
                    return Some(current);
                }
                current = node.parent?;
            }
            None
        })
        .or_else(|| {
            let schema = &doc.source.decoder.as_ref()?.schema;
            schema.def("NodeType")?.field("KEYFRAME_TRACK")?;
            (!doc.nodes.iter().any(|n| n.kind == "KEYFRAME_TRACK") && doc.internal_pages.len() == 1)
                .then(|| doc.internal_pages[0])
        })
}

/// One `parameterConsumptionMap` entry: `property` is the keyframe expression of `base`, driven
/// by the manual track `track`.
fn binding_entry(property: &str, base: f64, track: Guid) -> Val {
    let base_arg = Val::Obj(Obj::from([
        (
            "value",
            Val::Obj(Obj::from([("floatValue", Val::Float(base))])),
        ),
        ("dataType", Val::Enum(intern("FLOAT"))),
        ("resolvedDataType", Val::Enum(intern("FLOAT"))),
    ]));
    let parameter = Val::Obj(Obj::from([
        (
            "value",
            Val::Obj(Obj::from([(
                "manual",
                Val::Obj(Obj::from([(
                    "keyframeTrackId",
                    Val::Obj(Obj::from([("guid", track.to_val())])),
                )])),
            )])),
        ),
        ("type", Val::Enum(intern("MANUAL"))),
    ]));
    let track_arg = Val::Obj(Obj::from([
        (
            "value",
            Val::Obj(Obj::from([(
                "keyframeTrackParameterValue",
                Val::Obj(Obj::from([("parameters", Val::Arr(vec![parameter]))])),
            )])),
        ),
        (
            "dataType",
            Val::Enum(intern("KEYFRAME_TRACK_PARAMETER_DATA")),
        ),
        (
            "resolvedDataType",
            Val::Enum(intern("KEYFRAME_TRACK_PARAMETER_DATA")),
        ),
    ]));
    let expression = Val::Obj(Obj::from([
        ("expressionFunction", Val::Enum(intern("KEYFRAME"))),
        ("expressionArguments", Val::Arr(vec![base_arg, track_arg])),
    ]));
    Val::Obj(Obj::from([
        (
            "variableData",
            Val::Obj(Obj::from([
                (
                    "value",
                    Val::Obj(Obj::from([("expressionValue", expression)])),
                ),
                ("dataType", Val::Enum(intern("EXPRESSION"))),
                ("resolvedDataType", Val::Enum(intern("FLOAT"))),
            ])),
        ),
        ("variableField", Val::Enum(intern(property))),
    ]))
}

/// The keyframes of `track` with their times, in time order. Refuses a node that is not a track.
pub fn keyframes_by_time(doc: &Document, track: Guid) -> Result<Vec<(i64, &Node)>, FigError> {
    if doc.node(track).is_none_or(|n| n.kind != "KEYFRAME_TRACK") {
        return Err(FigError::malformed(format!(
            "{track} is not a keyframe track"
        )));
    }
    let mut frames = Vec::new();
    for id in doc.children(track) {
        let Some(keyframe) = doc.node(*id).filter(|n| n.kind == "KEYFRAME") else {
            continue;
        };
        let time = match keyframe.data.get("timelinePosition").map(Val::view) {
            None => 0,
            Some(Val::Int(t)) => *t,
            Some(_) => {
                return Err(FigError::malformed(format!(
                    "keyframe {} has no whole-µs timelinePosition",
                    keyframe.id
                )));
            }
        };
        frames.push((time, keyframe));
    }
    frames.sort_by_key(|(t, _)| *t);
    Ok(frames)
}

/// Values are written as one type, so every keyframe of the track must already be of it. An
/// empty track has no keyframe to say what its values are.
fn check_track_type(
    track: Guid,
    frames: &[(i64, &Node)],
    value_type: &str,
) -> Result<(), FigError> {
    if frames.is_empty() {
        return Err(FigError::malformed(format!(
            "{track} has no keyframe to type its values by"
        )));
    }
    let all_match = frames.iter().all(|(_, k)| {
        k.data
            .path(&["keyframeValue", "valueType"])
            .and_then(Val::as_str)
            == Some(value_type)
    });
    if all_match {
        Ok(())
    } else {
        Err(FigError::malformed(format!(
            "{track} is not a {value_type} track: its keyframes hold other value types"
        )))
    }
}

/// Numeric tracks a layer drives directly. Times and values belong to the track,
/// before the player's timeline offsets and base-value arithmetic.
pub fn numeric_tracks(data: &Val) -> Vec<(&str, Guid)> {
    tracks_of_type(data, "FLOAT")
}

/// Tracks a layer drives directly whose property resolves to `value_type` (`FLOAT`, `VECTOR`).
pub fn tracks_of_type<'a>(data: &'a Val, value_type: &str) -> Vec<(&'a str, Guid)> {
    let mut tracks = Vec::new();
    for entry in data
        .path(&["parameterConsumptionMap", "entries"])
        .map_or(&[][..], Val::items)
    {
        let Some(field) = entry.text("variableField") else {
            continue;
        };
        let Some(expr) = entry.path(&["variableData", "value", "expressionValue"]) else {
            continue;
        };
        if expr.text("expressionFunction") != Some("KEYFRAME") {
            continue;
        }
        let args = expr.get("expressionArguments").map_or(&[][..], Val::items);
        let Some((base, rest)) = args.split_first() else {
            continue;
        };
        if base.text("resolvedDataType") != Some(value_type) {
            continue;
        }
        for arg in rest {
            for param in arg
                .path(&["value", "keyframeTrackParameterValue", "parameters"])
                .map_or(&[][..], Val::items)
            {
                let Some(link) = param
                    .get("value")
                    .and_then(|v| v.get("manual").or_else(|| v.get("animationPreset")))
                else {
                    continue;
                };
                if let Some(id) = link
                    .path(&["keyframeTrackId", "guid"])
                    .and_then(Val::as_guid)
                {
                    tracks.push((field, id));
                }
            }
        }
    }
    tracks
}

fn check_bound_type(doc: &Document, track: Guid, value_type: &str) -> Result<(), FigError> {
    let is_bound = doc.nodes.iter().any(|node| {
        tracks_of_type(&node.data, value_type)
            .iter()
            .any(|(_, id)| *id == track)
    });
    if is_bound {
        Ok(())
    } else {
        Err(FigError::malformed(format!(
            "{track} is not bound to a {value_type} property"
        )))
    }
}

/// Refuses a number Figma cannot store: its keyframe floats are 32-bit.
fn finite(v: f64, what: &str) -> Result<(), FigError> {
    if (v as f32).is_finite() {
        Ok(())
    } else {
        Err(FigError::malformed(format!(
            "a keyframe {what} must be a finite number"
        )))
    }
}

fn vector_value(x: f64, y: f64) -> Val {
    Val::Obj(Obj::from([
        (
            "value",
            Val::Obj(Obj::from([(
                "vectorValue",
                Val::Obj(Obj::from([("x", Val::Float(x)), ("y", Val::Float(y))])),
            )])),
        ),
        ("valueType", Val::Enum(intern("VECTOR"))),
    ]))
}

fn float_value(value: f64) -> Val {
    Val::Obj(Obj::from([
        (
            "value",
            Val::Obj(Obj::from([("floatValue", Val::Float(value))])),
        ),
        ("valueType", Val::Enum(intern("FLOAT"))),
    ]))
}

fn easing_data(handles: [f64; 4]) -> Val {
    let [p1x, p1y, p2x, p2y] = handles.map(Val::Float);
    Val::Obj(Obj::from([
        ("easingType", Val::Enum(intern("CUSTOM_CUBIC"))),
        (
            "easingValue",
            Val::Obj(Obj::from([(
                "bezierEasing",
                Val::Obj(Obj::from([
                    ("p1x", p1x),
                    ("p1y", p1y),
                    ("p2x", p2x),
                    ("p2y", p2y),
                ])),
            )])),
        ),
    ]))
}
