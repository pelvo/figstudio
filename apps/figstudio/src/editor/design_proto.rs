//! The Design panel's Boolean & mask buttons and Prototype section (interactions, flow start,
//! scrolling), and the selection's connections drawn on the canvas.

use egui::{Color32, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use figstudio_fig::edit::vector_net::BooleanOp;
use figstudio_fig::edit::{
    Action, Comparison, Condition, EditOp, MAX_CONDITION_DEPTH, MaskKind, ReactionSpec,
    TransitionSpec, Trigger, VarType, VarValue, reactions_of,
};
use figstudio_fig::tokens::{Collection, Tokens};
use figstudio_fig::{Document, Guid};

use crate::panels::design_section;
use crate::tab::Tab;

use super::commands::{EditCmd, run};
use super::design_component::{pick, pick_w};
use super::widgets::{button, num_field, text_field};
use super::{apply_tab_ops_ui, record_tab_error};
use crate::icons::Icon;

fn run_op(tab: &mut Tab, op: EditOp, label: &str) {
    let _ = apply_tab_ops_ui(tab, &[op], Some(label), None);
}

/// Union, Subtract, Intersect, Exclude and Use as mask for the selection; for a mask, its kind.
pub(super) fn boolean_mask(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let mask = match ids {
        [id] => tab
            .doc
            .node(*id)
            .filter(|n| n.data.flag("mask") == Some(true))
            .map(
                |n| match (n.data.text("maskType"), n.data.flag("maskIsOutline")) {
                    (_, Some(true)) | (Some("OUTLINE"), _) => "outline",
                    (Some("LUMINANCE"), _) => "luminance",
                    _ => "alpha",
                },
            ),
        _ => None,
    };
    if ids.len() < 2 && mask.is_none() {
        return;
    }
    design_section(ui, "Boolean & mask", |ui| {
        if ids.len() >= 2 {
            if tab.shape_builder.is_some() {
                ui.label("Click regions to keep. Alt-click to deselect. Enter replaces the selected layers. Escape cancels.");
            } else if ui
                .button("Shape Builder")
                .on_hover_text("Choose editable regions from overlapping layers")
                .clicked()
            {
                let result = super::shape_builder_begin(tab, ids);
                record_tab_error(tab, result);
            }
            ui.horizontal_wrapped(|ui| {
                for (text, op) in [
                    ("Union", BooleanOp::Union),
                    ("Subtract", BooleanOp::Subtract),
                    ("Intersect", BooleanOp::Intersect),
                    ("Exclude", BooleanOp::Exclude),
                ] {
                    let cmd = EditCmd::Boolean(op);
                    let r = ui
                        .add_enabled_ui(cmd.enabled(tab), |ui| button(ui, text, cmd.label()))
                        .inner;
                    if r.clicked() {
                        let res = run(tab, cmd);
                        record_tab_error(tab, res);
                    }
                }
            });
            // Figma masks with the bottom layer: it is the one the command turns into a mask.
            if button(ui, "Use as mask", "Mask with the bottom layer").clicked() {
                let bottom = ids.iter().copied().min_by_key(|id| {
                    tab.doc
                        .node(*id)
                        .and_then(|n| n.parent)
                        .map(|p| tab.doc.children(p).iter().position(|c| c == id))
                });
                if let Some(b) = bottom {
                    run_op(
                        tab,
                        EditOp::SetMask {
                            target: b,
                            mask: Some(MaskKind::Alpha),
                        },
                        "Use as mask",
                    );
                }
            }
        }
        if let (Some(kind), [id]) = (mask, ids) {
            let id = *id;
            ui.vertical(|ui| {
                let kinds = [
                    ("alpha".to_string(), "Alpha".to_string()),
                    ("outline".to_string(), "Outline".to_string()),
                    ("luminance".to_string(), "Luminance".to_string()),
                ];
                if let Some(k) = pick(ui, "Mask type", Some(&kind.to_string()), &kinds) {
                    let mask = match k.as_str() {
                        "outline" => MaskKind::Outline,
                        "luminance" => MaskKind::Luminance,
                        _ => MaskKind::Alpha,
                    };
                    run_op(
                        tab,
                        EditOp::SetMask {
                            target: id,
                            mask: Some(mask),
                        },
                        "Mask type",
                    );
                }
                if button(ui, "Stop masking", "Stop masking").clicked() {
                    run_op(
                        tab,
                        EditOp::SetMask {
                            target: id,
                            mask: None,
                        },
                        "Stop masking",
                    );
                }
            });
        }
    });
}

fn trigger_key(t: &Trigger) -> String {
    match t {
        Trigger::OnClick => "on_click",
        Trigger::OnHover => "on_hover",
        Trigger::OnPress => "on_press",
        Trigger::OnDrag => "on_drag",
        Trigger::MouseEnter => "mouse_enter",
        Trigger::MouseLeave => "mouse_leave",
        Trigger::MouseDown => "mouse_down",
        Trigger::MouseUp => "mouse_up",
        Trigger::AfterTimeout { .. } => "after_delay",
    }
    .into()
}

fn trigger_of(key: &str) -> Trigger {
    match key {
        "on_hover" => Trigger::OnHover,
        "on_press" => Trigger::OnPress,
        "on_drag" => Trigger::OnDrag,
        "mouse_enter" => Trigger::MouseEnter,
        "mouse_leave" => Trigger::MouseLeave,
        "mouse_down" => Trigger::MouseDown,
        "mouse_up" => Trigger::MouseUp,
        "after_delay" => Trigger::AfterTimeout { ms: 800.0 },
        _ => Trigger::OnClick,
    }
}

fn action_key(a: &Action) -> String {
    match a {
        Action::Navigate { .. } => "navigate",
        Action::Overlay { .. } => "overlay",
        Action::Swap { .. } => "swap",
        Action::ChangeTo { .. } => "change_to",
        Action::ScrollTo { .. } => "scroll_to",
        Action::Back => "back",
        Action::Close => "close",
        Action::Url { .. } => "url",
        Action::SetVariable { .. } => "set_variable",
        Action::SetVariableMode { .. } => "set_variable_mode",
        Action::Conditional { .. } => "conditional",
    }
    .into()
}

fn destination(a: &Action) -> Option<Guid> {
    match a {
        Action::Navigate { to, .. }
        | Action::Overlay { to, .. }
        | Action::Swap { to, .. }
        | Action::ChangeTo { to, .. }
        | Action::ScrollTo { to, .. } => Some(*to),
        _ => None,
    }
}

/// The first frame on the page other than the layer's own top-level frame, as a navigation;
/// Back when there is none.
fn default_navigation(tab: &Tab, id: Guid) -> Action {
    let to = destinations(tab, id, false)
        .into_iter()
        .map(|(g, _)| g)
        .find(|g| Some(*g) != top_frame(&tab.doc, id));
    to.map_or(Action::Back, |to| Action::Navigate {
        to,
        transition: None,
    })
}

/// The variables a "Set variable" action can set (id, type, name), by name. Only colour, number,
/// string and bool variables have a literal value to set.
fn settable_variables(tokens: &Tokens) -> Vec<(Guid, VarType, String)> {
    let mut out: Vec<_> = tokens
        .variables()
        .filter_map(|v| {
            let t = match v.resolved_type.as_deref()? {
                "COLOR" => VarType::Color,
                "FLOAT" => VarType::Number,
                "STRING" => VarType::String,
                "BOOLEAN" => VarType::Bool,
                _ => return None,
            };
            Some((v.id, t, v.name.clone()))
        })
        .collect();
    out.sort_by(|a, b| a.2.cmp(&b.2));
    out
}

/// The value a newly chosen variable of type `t` is set to.
fn default_value(t: VarType) -> VarValue {
    match t {
        VarType::Color => VarValue::Color("#000000".into()),
        VarType::Number => VarValue::Number(0.0),
        VarType::String => VarValue::String(String::new()),
        VarType::Bool => VarValue::Bool(false),
    }
}

/// The top-level frame holding `id` (itself when it is one).
fn top_frame(doc: &Document, id: Guid) -> Option<Guid> {
    let mut cur = id;
    for _ in 0..4096 {
        let n = doc.node(cur)?;
        let parent = n.parent?;
        if doc.node(parent)?.kind == "CANVAS" {
            return Some(cur);
        }
        cur = parent;
    }
    None
}

/// Where an action can go: the page's top-level frames (for Scroll to, the layers in this
/// layer's frame).
fn destinations(tab: &Tab, id: Guid, scroll: bool) -> Vec<(Guid, String)> {
    let doc = &tab.doc;
    if scroll {
        let mut out = Vec::new();
        let mut stack: Vec<Guid> = top_frame(doc, id)
            .map(|f| doc.children(f).to_vec())
            .unwrap_or_default();
        while let Some(c) = stack.pop() {
            if out.len() >= 300 {
                break;
            }
            if let Some(n) = doc.node(c) {
                out.push((c, n.name.clone()));
                stack.extend(doc.children(c).iter().copied());
            }
        }
        return out;
    }
    doc.children(tab.page)
        .iter()
        .filter_map(|c| doc.node(*c))
        .filter(|n| navigation_frame(n))
        .map(|n| (n.id, n.name.clone()))
        .collect()
}

/// What "Change to" can show: the component variants beside `to` (its set's other variants).
fn variants(tab: &Tab, to: Guid) -> Vec<(Guid, String)> {
    let doc = &tab.doc;
    let Some(parent) = doc.node(to).and_then(|n| n.parent) else {
        return Vec::new();
    };
    doc.children(parent)
        .iter()
        .filter_map(|c| doc.node(*c))
        .filter(|n| n.kind == "SYMBOL")
        .map(|n| (n.id, n.name.clone()))
        .collect()
}

fn navigation_frame(node: &figstudio_fig::Node) -> bool {
    matches!(
        node.kind.as_str(),
        "FRAME" | "SYMBOL" | "INSTANCE" | "SECTION"
    )
}

/// The Prototype section: interactions, and for frames the flow start and scrolling.
pub(super) fn prototype(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let [id] = ids else { return };
    let id = *id;
    let doc = &tab.doc;
    let Some(node) = doc.node(id) else { return };
    let top_level = node
        .parent
        .and_then(|p| doc.node(p))
        .is_some_and(|p| p.kind == "CANVAS");
    let is_frame = matches!(node.kind.as_str(), "FRAME" | "SYMBOL" | "INSTANCE")
        && !figstudio_fig::edit::groups::is_group(node);
    // Scrolling belongs to frames: a group (a fit-to-content frame) does not scroll.
    let in_frame = node.parent.and_then(|p| doc.node(p)).is_some_and(|p| {
        matches!(p.kind.as_str(), "FRAME" | "SYMBOL" | "INSTANCE")
            && !figstudio_fig::edit::groups::is_group(p)
    });
    let reactions = reactions_of(doc, id);
    let stored = node
        .data
        .get("prototypeInteractions")
        .map_or(0, |v| v.items().len());
    let flow = node
        .data
        .path(&["prototypeStartingPoint", "name"])
        .and_then(figstudio_fig::Val::as_str)
        .map(str::to_owned);
    let overflow = node
        .data
        .text("scrollDirection")
        .unwrap_or("NONE")
        .to_ascii_lowercase();
    let behavior = match node.data.text("scrollBehavior") {
        Some("FIXED_WHEN_CHILD_OF_SCROLLING_FRAME") => "fixed",
        Some("STICKY_SCROLLS") => "sticky",
        _ => "scrolls",
    };
    let overlay_position = node
        .data
        .text("overlayPositionType")
        .unwrap_or("CENTER")
        .to_ascii_lowercase();
    let close_on_click_outside =
        node.data.text("overlayBackgroundInteraction") == Some("CLOSE_ON_CLICK_OUTSIDE");
    let add = reactions.is_some().then_some("Add interaction");
    let clicked = crate::kit::card(ui, "Prototype", add, true, |ui| {
        match &reactions {
            Some(list) => {
                for (i, r) in list.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    interaction(ui, tab, id, list, i, r);
                }
            }
            None => {
                ui.label(format!(
                    "{stored} interactions this panel cannot edit (conditional or media actions, or a kind it does not know); they are kept."
                ));
            }
        }
        if top_level {
            ui.vertical(|ui| {
                let mut on = flow.is_some();
                let r = crate::kit::switch(ui, "Flow starting point", &mut on);
                crate::a11y::author(&r, "design.flow-start");
                if r.changed() {
                    let name = on.then(|| "Flow 1".to_string());
                    run_op(
                        tab,
                        EditOp::SetFlowStart { frame: id, name },
                        "Flow starting point",
                    );
                }
                if let Some(name) = &flow
                    && let Some(n) = text_field(ui, "Flow name", name, 100.0)
                {
                    run_op(
                        tab,
                        EditOp::SetFlowStart {
                            frame: id,
                            name: Some(n),
                        },
                        "Rename flow",
                    );
                }
            });
        }
        if is_frame {
            ui.horizontal(|ui| {
                ui.label("Overlay placement");
                let options: Vec<(String, String)> = [
                    ("center", "Center"),
                    ("top_left", "Top left"),
                    ("top_center", "Top center"),
                    ("top_right", "Top right"),
                    ("bottom_left", "Bottom left"),
                    ("bottom_center", "Bottom center"),
                    ("bottom_right", "Bottom right"),
                    ("manual", "Manual"),
                ]
                .iter()
                .map(|(key, label)| (key.to_string(), label.to_string()))
                .collect();
                if let Some(position) =
                    pick(ui, "Overlay position", Some(&overlay_position), &options)
                {
                    run_op(
                        tab,
                        EditOp::SetOverlaySettings {
                            target: id,
                            position: Some(position),
                            close_on_click_outside: None,
                        },
                        "Overlay position",
                    );
                }
            });
            let mut close = close_on_click_outside;
            let response =
                crate::kit::switch(ui, "Close overlay when clicking outside", &mut close);
            crate::a11y::author(&response, "design.close-overlay-outside");
            if response.changed() {
                run_op(
                    tab,
                    EditOp::SetOverlaySettings {
                        target: id,
                        position: None,
                        close_on_click_outside: Some(close),
                    },
                    "Overlay outside click",
                );
            }
            ui.horizontal(|ui| {
                ui.label("Overflow");
                let opts: Vec<(String, String)> = [
                    ("none", "No scrolling"),
                    ("horizontal", "Horizontal"),
                    ("vertical", "Vertical"),
                    ("both", "Both directions"),
                ]
                .iter()
                .map(|(k, l)| (k.to_string(), l.to_string()))
                .collect();
                if let Some(v) = pick(ui, "Overflow scrolling", Some(&overflow), &opts) {
                    run_op(
                        tab,
                        EditOp::SetScrollBehavior {
                            target: id,
                            overflow: Some(v),
                            behavior: None,
                        },
                        "Overflow scrolling",
                    );
                }
            });
        }
        if in_frame {
            ui.horizontal(|ui| {
                ui.label("When scrolling");
                let opts: Vec<(String, String)> = [
                    ("scrolls", "Scroll with parent"),
                    ("fixed", "Fixed"),
                    ("sticky", "Sticky"),
                ]
                .iter()
                .map(|(k, l)| (k.to_string(), l.to_string()))
                .collect();
                if let Some(v) = pick(
                    ui,
                    "Position when scrolling",
                    Some(&behavior.to_string()),
                    &opts,
                ) {
                    run_op(
                        tab,
                        EditOp::SetScrollBehavior {
                            target: id,
                            overflow: None,
                            behavior: Some(v),
                        },
                        "Scroll behavior",
                    );
                }
            });
        }
    });
    if clicked {
        let mut list = reactions.clone().unwrap_or_default();
        list.push(ReactionSpec {
            trigger: Trigger::OnClick,
            actions: vec![default_navigation(tab, id)],
            transition: Some("instant".into()),
            duration: None,
            easing: None,
        });
        run_op(
            tab,
            EditOp::SetReactions {
                target: id,
                reactions: list,
            },
            "Add interaction",
        );
    }
}

/// One condition, `depth` levels deep (the top one is 1), at `path`: "" for the top, then "2",
/// "2.1" and so on. A comparison shows its variable, operator and value; `and` and `or` show
/// their combinator and conditions one level deeper; `not` wraps one. Returns the condition with
/// the change the user made, if any.
fn condition_node(
    ui: &mut Ui,
    settable: &[(Guid, VarType, String)],
    node: &Condition,
    tag: &str,
    path: &str,
    depth: usize,
) -> Option<Condition> {
    let label = |what: &str| {
        if path.is_empty() {
            format!("{tag} {what}")
        } else {
            format!("{tag} condition {path} {what}")
        }
    };
    let child_path = |i: usize| {
        if path.is_empty() {
            (i + 1).to_string()
        } else {
            format!("{path}.{}", i + 1)
        }
    };
    let nest = depth < MAX_CONDITION_DEPTH;
    let mut next = None;
    ui.horizontal(|ui| {
        ui.add_space(14.0 * (depth - 1) as f32);
        ui.vertical(|ui| {
            match node {
                Condition::Compare {
                    variable,
                    comparison,
                    value,
                } => {
                    next = compare_row(ui, settable, *variable, *comparison, value, &label);
                    if nest
                        && button(ui, "Add condition", &label("add condition")).clicked()
                        && let Some(other) = default_condition(settable)
                    {
                        next = Some(Condition::And {
                            and: vec![node.clone(), other],
                        });
                    }
                }
                Condition::And { and: children } | Condition::Or { or: children } => {
                    let is_and = matches!(node, Condition::And { .. });
                    let options = [(true, "All of".to_owned()), (false, "Any of".to_owned())];
                    if let Some(and) = pick(ui, &label("combinator"), Some(&is_and), &options) {
                        next = Some(combinator(and, children.clone()));
                    }
                    for (i, child) in children.iter().enumerate() {
                        if let Some(changed) =
                            condition_node(ui, settable, child, tag, &child_path(i), depth + 1)
                        {
                            let mut all = children.clone();
                            all[i] = changed;
                            next = Some(combinator(is_and, all));
                        }
                        if children.len() > 2
                            && button(
                                ui,
                                "Remove",
                                &format!("Remove {tag} condition {}", child_path(i)),
                            )
                            .clicked()
                        {
                            let mut all = children.clone();
                            all.remove(i);
                            next = Some(combinator(is_and, all));
                        }
                    }
                    if nest
                        && button(ui, "Add condition", &label("add condition")).clicked()
                        && let Some(other) = default_condition(settable)
                    {
                        let mut all = children.clone();
                        all.push(other);
                        next = Some(combinator(is_and, all));
                    }
                }
                Condition::Not { not } => {
                    if let Some(changed) =
                        condition_node(ui, settable, not, tag, &child_path(0), depth + 1)
                    {
                        next = Some(Condition::Not {
                            not: Box::new(changed),
                        });
                    }
                }
            }
            let is_not = matches!(node, Condition::Not { .. });
            if (is_not || nest)
                && button(ui, if is_not { "Remove not" } else { "Not" }, &label("not")).clicked()
            {
                next = Some(match node {
                    Condition::Not { not } => (**not).clone(),
                    other => Condition::Not {
                        not: Box::new(other.clone()),
                    },
                });
            }
        });
    });
    next
}

/// The variable, operator and value rows of one comparison; returns the comparison with the
/// change the user made, if any.
fn compare_row(
    ui: &mut Ui,
    settable: &[(Guid, VarType, String)],
    variable: Guid,
    comparison: Comparison,
    value: &VarValue,
    label: &dyn Fn(&str) -> String,
) -> Option<Condition> {
    let mut next = None;
    let names: Vec<(Guid, String)> = settable
        .iter()
        .map(|(g, _, name)| (*g, name.clone()))
        .collect();
    if let Some(picked) = pick(ui, &label("variable"), Some(&variable), &names)
        && let Some((_, t, _)) = settable.iter().find(|(g, _, _)| *g == picked)
    {
        next = Some(Condition::Compare {
            variable: picked,
            comparison: if comparison.orders_numbers() && !matches!(t, VarType::Number) {
                Comparison::Equals
            } else {
                comparison
            },
            value: default_value(*t),
        });
    }
    // Ordering needs a number variable; the other operators compare any type.
    let number = settable
        .iter()
        .any(|(g, t, _)| *g == variable && matches!(t, VarType::Number));
    let operators: Vec<(Comparison, String)> = [
        (Comparison::Equals, "Equals"),
        (Comparison::NotEquals, "Does not equal"),
        (Comparison::LessThan, "Is less than"),
        (Comparison::LessOrEqual, "Is less than or equal to"),
        (Comparison::GreaterThan, "Is greater than"),
        (Comparison::GreaterOrEqual, "Is greater than or equal to"),
    ]
    .into_iter()
    .filter(|(c, _)| number || !c.orders_numbers())
    .map(|(c, label)| (c, label.into()))
    .collect();
    if let Some(op) = pick(ui, &label("operator"), Some(&comparison), &operators) {
        next = Some(Condition::Compare {
            variable,
            comparison: op,
            value: value.clone(),
        });
    }
    let value_name = label("value");
    let new_value = match value {
        VarValue::Bool(b) => pick(
            ui,
            &value_name,
            Some(b),
            &[(true, "True".into()), (false, "False".into())],
        )
        .map(VarValue::Bool),
        VarValue::Number(x) => {
            num_field(ui, "value", &value_name, Some(*x), 0.1, 72.0).map(VarValue::Number)
        }
        VarValue::String(s) => {
            text_field(ui, &value_name, s, ui.available_width()).map(VarValue::String)
        }
        VarValue::Color(hex) => {
            text_field(ui, &value_name, hex, ui.available_width()).map(VarValue::Color)
        }
        VarValue::Alias(_) | VarValue::UseResolved => None,
    };
    if let Some(new) = new_value {
        next = Some(Condition::Compare {
            variable,
            comparison,
            value: new,
        });
    }
    next
}

/// `and` of `children` when `is_and`, else `or` of them.
fn combinator(is_and: bool, children: Vec<Condition>) -> Condition {
    if is_and {
        Condition::And { and: children }
    } else {
        Condition::Or { or: children }
    }
}

/// A comparison of the first variable the document has with its default value, for a new
/// condition.
fn default_condition(settable: &[(Guid, VarType, String)]) -> Option<Condition> {
    let (variable, t, _) = settable.first()?;
    Some(Condition::Compare {
        variable: *variable,
        comparison: Comparison::Equals,
        value: default_value(*t),
    })
}

/// Top-level and conditional actions share controls. Only clone the edited path.
fn action_rows(
    ui: &mut Ui,
    tab: &Tab,
    id: Guid,
    rows: &[Action],
    tokens: &Tokens,
    prefix: &str,
    interaction: Option<(usize, &ReactionSpec)>,
) -> Option<(Vec<Action>, &'static str)> {
    let settable = settable_variables(tokens);
    let mut collections: Vec<&Collection> = tokens.collections().collect();
    collections.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    let branch = interaction.is_none();
    for (j, a) in rows.iter().enumerate() {
        let tag = match interaction {
            Some(_) if j == 0 => prefix.to_owned(),
            Some(_) => format!("{prefix} action {}", j + 1),
            None => format!("{prefix} {}", j + 1),
        };
        let remove_label = match interaction {
            Some((n, _)) => format!("Remove action {} of interaction {n}", j + 1),
            None => format!("Remove {tag}"),
        };
        let mut remove = false;
        let mut edit = None;
        let mut write_action = |action: Action, label: &'static str| {
            edit = Some((action, label));
        };
        let mut actions: Vec<(String, String)> = [
            ("navigate", "Navigate to"),
            ("overlay", "Open overlay"),
            ("swap", "Swap overlay"),
            ("scroll_to", "Scroll to"),
            ("back", "Back"),
            ("close", "Close overlay"),
            ("url", "Open link"),
        ]
        .iter()
        .map(|(k, l)| (k.to_string(), l.to_string()))
        .collect();
        // "Change to" needs the layer's component variants: kept where a file already has it,
        // not offered for a new interaction (Figma greys it out outside a component set too).
        if matches!(a, Action::ChangeTo { .. }) {
            actions.insert(2, ("change_to".into(), "Change to".into()));
        }
        // Offered only where the document has a variable to set, or the action already sets one.
        if !settable.is_empty() || matches!(a, Action::SetVariable { .. }) {
            actions.push(("set_variable".into(), "Set variable".into()));
        }
        if !collections.is_empty() || matches!(a, Action::SetVariableMode { .. }) {
            actions.push(("set_variable_mode".into(), "Set variable mode".into()));
        }
        if !settable.is_empty() || matches!(a, Action::Conditional { .. }) {
            actions.push(("conditional".into(), "Add condition".into()));
        }
        let key = action_key(a);
        let removable = branch || rows.len() > 1;
        ui.horizontal(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let width = ui.available_width()
                - if removable {
                    crate::kit::FIELD_H + gap
                } else {
                    0.0
                };
            if let Some(k) = pick_w(ui, &format!("{tag} action"), Some(&key), &actions, width) {
                let first = destinations(tab, id, k == "scroll_to")
                    .into_iter()
                    .map(|(g, _)| g)
                    .find(|g| Some(*g) != top_frame(&tab.doc, id));
                let to = destination(a).or(first);
                let action = match (k.as_str(), to) {
                    ("navigate", Some(to)) => Action::Navigate {
                        to,
                        transition: None,
                    },
                    ("overlay", Some(to)) => Action::Overlay {
                        to,
                        transition: None,
                    },
                    ("swap", Some(to)) => Action::Swap {
                        to,
                        transition: None,
                    },
                    ("change_to", Some(to)) => Action::ChangeTo {
                        to,
                        transition: None,
                    },
                    ("scroll_to", Some(to)) => Action::ScrollTo {
                        to,
                        transition: None,
                    },
                    ("close", _) => Action::Close,
                    ("url", _) => Action::Url {
                        url: "https://".into(),
                    },
                    ("set_variable", _) => match settable.first() {
                        Some((variable, t, _)) => Action::SetVariable {
                            variable: *variable,
                            value: default_value(*t),
                        },
                        None => Action::Back,
                    },
                    ("set_variable_mode", _) => match collections
                        .first()
                        .and_then(|c| Some((c.id, c.modes.first()?.id)))
                    {
                        Some((collection, mode)) => Action::SetVariableMode { collection, mode },
                        None => Action::Back,
                    },
                    ("conditional", _) => match settable.first() {
                        Some((variable, t, _)) => Action::Conditional {
                            condition: Condition::Compare {
                                variable: *variable,
                                comparison: Comparison::Equals,
                                value: default_value(*t),
                            },
                            then: vec![default_navigation(tab, id)],
                            otherwise: Vec::new(),
                        },
                        None => Action::Back,
                    },
                    _ => Action::Back,
                };
                write_action(action, "Interaction action");
            }
            if removable && crate::kit::icon_action(ui, Icon::Minus, &remove_label).clicked() {
                remove = true;
            }
        });
        match a {
            Action::Conditional {
                condition,
                then,
                otherwise,
            } => {
                if let Some(next) = condition_node(ui, &settable, condition, &tag, "", 1) {
                    let mut written = a.clone();
                    if let Action::Conditional { condition, .. } = &mut written {
                        *condition = next;
                    }
                    write_action(written, "Condition");
                }
                for (label, children) in [("Then", then), ("Else", otherwise)] {
                    ui.label(label);
                    let path = format!("{tag} {label}");
                    let mut change = action_rows(ui, tab, id, children, tokens, &path, None);
                    if button(
                        ui,
                        &format!("Add {label} action"),
                        &format!("{tag} add {label} action"),
                    )
                    .clicked()
                    {
                        let mut next = children.clone();
                        next.push(default_navigation(tab, id));
                        change = Some((next, "Add branch action"));
                    }
                    if let Some((actions, description)) = change {
                        let mut next = a.clone();
                        if let Action::Conditional {
                            then, otherwise, ..
                        } = &mut next
                        {
                            if label == "Then" {
                                *then = actions;
                            } else {
                                *otherwise = actions;
                            }
                        }
                        write_action(next, description);
                    }
                }
            }
            Action::SetVariableMode { collection, mode } => {
                let names: Vec<(Guid, String)> =
                    collections.iter().map(|c| (c.id, c.name.clone())).collect();
                if let Some(c) = pick(ui, &format!("{tag} collection"), Some(collection), &names)
                    && let Some(first) = collections
                        .iter()
                        .find(|x| x.id == c)
                        .and_then(|x| x.modes.first())
                {
                    write_action(
                        Action::SetVariableMode {
                            collection: c,
                            mode: first.id,
                        },
                        "Interaction variable mode",
                    );
                }
                if let Some(c) = collections.iter().find(|c| c.id == *collection) {
                    let modes: Vec<(Guid, String)> =
                        c.modes.iter().map(|m| (m.id, m.name.clone())).collect();
                    if let Some(m) = pick(ui, &format!("{tag} mode"), Some(mode), &modes) {
                        write_action(
                            Action::SetVariableMode {
                                collection: *collection,
                                mode: m,
                            },
                            "Interaction variable mode",
                        );
                    }
                }
            }
            Action::Url { url } => {
                if let Some(u) = text_field(ui, &format!("{tag} link"), url, ui.available_width()) {
                    write_action(Action::Url { url: u }, "Interaction link");
                }
            }
            Action::SetVariable { variable, value } => {
                let names: Vec<(Guid, String)> = settable
                    .iter()
                    .map(|(g, _, name)| (*g, name.clone()))
                    .collect();
                if let Some(v) = pick(ui, &format!("{tag} variable"), Some(variable), &names)
                    && let Some((_, t, _)) = settable.iter().find(|(g, _, _)| *g == v)
                {
                    let value = default_value(*t);
                    write_action(
                        Action::SetVariable { variable: v, value },
                        "Interaction variable",
                    );
                }
                let value_name = format!("{tag} value");
                let new_value = match value {
                    VarValue::Bool(b) => pick(
                        ui,
                        &value_name,
                        Some(b),
                        &[(true, "True".to_string()), (false, "False".to_string())],
                    )
                    .map(VarValue::Bool),
                    VarValue::Number(x) => num_field(ui, "value", &value_name, Some(*x), 0.1, 72.0)
                        .map(VarValue::Number),
                    VarValue::String(s) => {
                        text_field(ui, &value_name, s, ui.available_width()).map(VarValue::String)
                    }
                    VarValue::Color(hex) => {
                        text_field(ui, &value_name, hex, ui.available_width()).map(VarValue::Color)
                    }
                    // A stored action holds a literal value; aliases are not read from one.
                    VarValue::Alias(_) | VarValue::UseResolved => None,
                };
                if let Some(value) = new_value {
                    write_action(
                        Action::SetVariable {
                            variable: *variable,
                            value,
                        },
                        "Interaction value",
                    );
                }
            }
            a => {
                if let Some(to) = destination(a) {
                    let opts = if matches!(a, Action::ChangeTo { .. }) {
                        variants(tab, to)
                    } else {
                        destinations(tab, id, matches!(a, Action::ScrollTo { .. }))
                    };
                    if let Some(g) = pick(ui, &format!("{tag} destination"), Some(&to), &opts) {
                        // Keeps the action's own transition, if it sets one.
                        let action = match a.clone() {
                            Action::Navigate { transition, .. } => {
                                Action::Navigate { to: g, transition }
                            }
                            Action::Overlay { transition, .. } => {
                                Action::Overlay { to: g, transition }
                            }
                            Action::Swap { transition, .. } => Action::Swap { to: g, transition },
                            Action::ChangeTo { transition, .. } => {
                                Action::ChangeTo { to: g, transition }
                            }
                            Action::ScrollTo { transition, .. } => {
                                Action::ScrollTo { to: g, transition }
                            }
                            other => other,
                        };
                        write_action(action, "Interaction destination");
                    }
                }
            }
        }

        // An action that goes somewhere can play its own transition; a lone action plays the
        // interaction's, so the control is offered only among several.
        if let Some((_, reaction)) = interaction
            && rows.len() > 1
            && destination(a).is_some()
        {
            ui.horizontal(|ui| {
                ui.label("Transition");
                let mut options =
                    vec![("interaction".to_owned(), "Same as interaction".to_owned())];
                options.extend(
                    TRANSITIONS
                        .iter()
                        .map(|(k, l)| (k.to_string(), l.to_string())),
                );
                let current = a
                    .transition()
                    .map_or("interaction", |t| {
                        t.transition.as_deref().unwrap_or("instant")
                    })
                    .to_owned();
                let label = format!("{prefix} action {} transition", j + 1);
                if let Some(choice) = pick(ui, &label, Some(&current), &options) {
                    let own = match choice.as_str() {
                        "interaction" => None,
                        key => Some(TransitionSpec {
                            transition: Some(key.to_owned()),
                            duration: if key == "instant" {
                                None
                            } else {
                                reaction.duration.or(Some(0.3))
                            },
                            easing: reaction.easing.clone(),
                        }),
                    };
                    let mut next = a.clone();
                    next.set_transition(own);
                    write_action(next, "Interaction action transition");
                }
            });
        }

        if remove {
            let mut next = rows.to_vec();
            next.remove(j);
            return Some((next, "Remove action"));
        }
        if let Some((action, label)) = edit {
            let mut next = rows.to_vec();
            next[j] = action;
            return Some((next, label));
        }
    }
    None
}

/// The animations the panel offers, by their spec names.
const TRANSITIONS: [(&str, &str); 6] = [
    ("instant", "Instant"),
    ("dissolve", "Dissolve"),
    ("smart_animate", "Smart animate"),
    ("move_in", "Move in"),
    ("push", "Push"),
    ("slide_in", "Slide in"),
];

/// One interaction: trigger, action and destination, transition and duration, remove.
fn interaction(
    ui: &mut Ui,
    tab: &mut Tab,
    id: Guid,
    list: &[ReactionSpec],
    i: usize,
    r: &ReactionSpec,
) {
    let n = i + 1;
    let write = |tab: &mut Tab, r: ReactionSpec, label: &str| {
        let mut all = list.to_vec();
        all[i] = r;
        run_op(
            tab,
            EditOp::SetReactions {
                target: id,
                reactions: all,
            },
            label,
        );
    };
    ui.horizontal(|ui| {
        let triggers: Vec<(String, String)> = [
            ("on_click", "On click"),
            ("on_hover", "While hovering"),
            ("on_press", "While pressing"),
            ("on_drag", "On drag"),
            ("mouse_enter", "Mouse enter"),
            ("mouse_leave", "Mouse leave"),
            ("mouse_down", "Mouse down"),
            ("mouse_up", "Mouse up"),
            ("after_delay", "After delay"),
        ]
        .iter()
        .map(|(k, l)| (k.to_string(), l.to_string()))
        .collect();
        let gap = ui.spacing().item_spacing.x;
        let delay = matches!(r.trigger, Trigger::AfterTimeout { .. });
        let width = ui.available_width()
            - crate::kit::FIELD_H
            - gap * 2.0
            - if delay { 72.0 + gap } else { 0.0 };
        if let Some(k) = pick_w(
            ui,
            &format!("Interaction {n} trigger"),
            Some(&trigger_key(&r.trigger)),
            &triggers,
            width,
        ) {
            write(
                tab,
                ReactionSpec {
                    trigger: trigger_of(&k),
                    ..r.clone()
                },
                "Interaction trigger",
            );
        }
        if let Trigger::AfterTimeout { ms } = r.trigger
            && let Some(v) = ui
                .allocate_ui(vec2(72.0, crate::kit::FIELD_H), |ui| {
                    num_field(
                        ui,
                        "ms",
                        &format!("Interaction {n} delay"),
                        Some(ms),
                        10.0,
                        44.0,
                    )
                })
                .inner
        {
            write(
                tab,
                ReactionSpec {
                    trigger: Trigger::AfterTimeout { ms: v.max(0.0) },
                    ..r.clone()
                },
                "Interaction delay",
            );
        }
        if crate::kit::icon_action(ui, Icon::Minus, &format!("Remove interaction {n}")).clicked() {
            let mut all = list.to_vec();
            all.remove(i);
            run_op(
                tab,
                EditOp::SetReactions {
                    target: id,
                    reactions: all,
                },
                "Remove interaction",
            );
        }
    });
    ui.vertical(|ui| {
        let tokens = Tokens::new(&tab.doc);
        if let Some((actions, label)) = action_rows(
            ui,
            tab,
            id,
            &r.actions,
            &tokens,
            &format!("Interaction {n}"),
            Some((n, r)),
        ) {
            let mut next = r.clone();
            next.actions = actions;
            write(tab, next, label);
        }
        if button(ui, "Add action", &format!("Add action to interaction {n}")).clicked() {
            let mut next = r.clone();
            next.actions.push(default_navigation(tab, id));
            write(tab, next, "Add action");
        }
    });
    let current = r.transition.clone().unwrap_or_else(|| "instant".into());
    ui.horizontal(|ui| {
        let transitions: Vec<(String, String)> = TRANSITIONS
            .iter()
            .map(|(k, l)| (k.to_string(), l.to_string()))
            .collect();
        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width()
            - if current != "instant" {
                72.0 + gap
            } else {
                0.0
            };
        if let Some(t) = pick_w(
            ui,
            &format!("Interaction {n} animation"),
            Some(&current),
            &transitions,
            width,
        ) {
            let duration = if t == "instant" {
                None
            } else {
                r.duration.or(Some(0.3))
            };
            write(
                tab,
                ReactionSpec {
                    transition: Some(t),
                    duration,
                    ..r.clone()
                },
                "Interaction animation",
            );
        }
        if current != "instant"
            && let Some(ms) = ui
                .allocate_ui(vec2(72.0, crate::kit::FIELD_H), |ui| {
                    num_field(
                        ui,
                        "ms",
                        &format!("Interaction {n} duration"),
                        r.duration.map(|d| d * 1000.0),
                        10.0,
                        44.0,
                    )
                })
                .inner
        {
            write(
                tab,
                ReactionSpec {
                    duration: Some((ms / 1000.0).max(0.0)),
                    ..r.clone()
                },
                "Interaction duration",
            );
        }
    });
    if current != "instant" {
        ui.horizontal(|ui| {
            ui.label("Easing");
            let options: Vec<_> = [
                ("default", "Default"),
                ("linear", "Linear"),
                ("ease_in", "Ease in"),
                ("ease_out", "Ease out"),
                ("ease_in_and_out", "Ease in and out"),
            ]
            .into_iter()
            .map(|(key, label)| (key, label.to_owned()))
            .collect();
            let easing = r.easing.as_deref().unwrap_or("default");
            if let Some(value) = pick(
                ui,
                &format!("Interaction {n} easing"),
                Some(&easing),
                &options,
            ) {
                write(
                    tab,
                    ReactionSpec {
                        easing: (value != "default").then(|| value.to_owned()),
                        ..r.clone()
                    },
                    "Interaction easing",
                );
            }
        });
    }
}

/// The selected layer's connections to frames on this page, in screen points: between the
/// sides that face each other (its right edge to a destination's left edge, or its left edge
/// to the right edge of one further left). Scroll targets sit inside its own frame: not drawn.
pub(crate) fn connections(tab: &Tab, origin: Pos2) -> Vec<(Pos2, Pos2)> {
    let (Some(id), true) = (tab.selection, tab.also.is_empty()) else {
        return Vec::new();
    };
    let (Some(list), Some(from)) = (
        reactions_of(&tab.doc, id),
        figstudio_render::node_bounds(&tab.doc, id),
    ) else {
        return Vec::new();
    };
    let screen = |x: f64, y: f64| tab.view.to_screen(origin, pos2(x as f32, y as f32));
    list.iter()
        .flat_map(|r| &r.actions)
        .filter(|a| !matches!(a, Action::ScrollTo { .. }))
        .filter_map(destination)
        .filter(|to| tab.doc.page_of(*to) == Some(tab.page))
        .filter_map(|to| figstudio_render::node_bounds(&tab.doc, to))
        .map(|b| {
            if b.center().x >= from.center().x {
                (screen(from.x1, from.center().y), screen(b.x0, b.center().y))
            } else {
                (screen(from.x0, from.center().y), screen(b.x1, b.center().y))
            }
        })
        .collect()
}

/// The draggable source handle and the live pointer endpoint, both in screen points.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ConnectionHandle {
    anchor: Pos2,
    centre: Pos2,
    preview: Option<Pos2>,
    pub captures_pointer: bool,
}

impl ConnectionHandle {
    pub(crate) fn paint(self, painter: &egui::Painter) {
        let accent = crate::theme::ACCENT;
        let stroke = Stroke::new(1.5, accent);
        if let Some(to) = self.preview {
            draw_connection(painter, self.centre, to);
        }
        painter.line_segment([self.anchor, self.centre], stroke);
        painter.circle_filled(self.centre, 7.0, accent);
        painter.line_segment(
            [self.centre - vec2(3.0, 0.0), self.centre + vec2(3.0, 0.0)],
            Stroke::new(1.25, Color32::WHITE),
        );
        painter.line_segment(
            [self.centre - vec2(0.0, 3.0), self.centre + vec2(0.0, 3.0)],
            Stroke::new(1.25, Color32::WHITE),
        );
    }
}

pub(crate) fn connection_input(
    ui: &mut Ui,
    tab: &mut Tab,
    canvas: Rect,
) -> Option<ConnectionHandle> {
    if !tab.also.is_empty()
        || tab.gradient.is_some()
        || tab.inner.is_some()
        || tab.text_select.is_some()
        || tab.vector_edit.is_some()
    {
        return None;
    }
    let source = tab.selection?;
    let node = tab.doc.node(source)?;
    if matches!(node.kind.as_str(), "DOCUMENT" | "CANVAS")
        || figstudio_render::hit_skippable(&node.data, true)
        || tab.doc.page_of(source) != Some(tab.page)
    {
        return None;
    }
    let bounds = figstudio_render::node_bounds(&tab.doc, source)?;
    let anchor = tab
        .view
        .to_screen(canvas.min, pos2(bounds.x1 as f32, bounds.center().y as f32));
    let centre = anchor + vec2(18.0, 0.0);
    let handle = Rect::from_center_size(centre, vec2(16.0, 16.0));
    if !canvas.contains_rect(handle) {
        return None;
    }
    let mut reactions = reactions_of(&tab.doc, source)?;
    let response = ui.interact(
        handle,
        ui.id().with(("prototype-source", tab.id, source)),
        Sense::drag(),
    );
    crate::a11y::name_field(&response, "Drag prototype connection");
    crate::a11y::author(&response, format!("prototype.connection.{source}"));
    let response = response.on_hover_cursor(egui::CursorIcon::Grab);
    let released = response.drag_stopped_by(egui::PointerButton::Primary);
    let cursor = ui
        .input(|input| input.pointer.interact_pos())
        .filter(|p| canvas.contains(*p));
    if released && let Some(pos) = cursor {
        let p = tab.view.to_page(canvas.min, pos);
        let point = figstudio_render::kurbo::Point::new(f64::from(p.x), f64::from(p.y));
        let hit = tab.pick_cache.page_chain(tab, point).last().copied();
        if let Some(target) = hit.and_then(|id| top_frame(&tab.doc, id))
            && target != source
            && let Some(frame) = tab.doc.node(target)
            && navigation_frame(frame)
            && figstudio_render::hits_layer(
                &tab.doc,
                target,
                figstudio_render::absolute_transform(&tab.doc, target),
                point,
                crate::canvas::hit_options(tab.view.zoom),
            )
        {
            reactions.push(ReactionSpec {
                trigger: Trigger::OnClick,
                actions: vec![Action::Navigate {
                    to: target,
                    transition: None,
                }],
                transition: None,
                duration: None,
                easing: None,
            });
            run_op(
                tab,
                EditOp::SetReactions {
                    target: source,
                    reactions,
                },
                "Connect prototype",
            );
        }
    }
    Some(ConnectionHandle {
        anchor,
        centre,
        preview: cursor.filter(|_| response.dragged_by(egui::PointerButton::Primary)),
        captures_pointer: response.is_pointer_button_down_on() || response.dragged() || released,
    })
}

/// Draws [`connections`]: a curve with a dot at the start and an arrow at the end.
pub(crate) fn noodles(painter: &egui::Painter, tab: &Tab, origin: Pos2) {
    for (a, z) in connections(tab, origin) {
        draw_connection(painter, a, z);
    }
}

fn draw_connection(painter: &egui::Painter, a: Pos2, z: Pos2) {
    let stroke = Stroke::new(1.5, crate::theme::ACCENT);
    let dir = if z.x >= a.x { 1.0 } else { -1.0 };
    let bend = ((z.x - a.x).abs() / 2.0).max(40.0) * dir;
    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
        [a, a + vec2(bend, 0.0), z - vec2(bend, 0.0), z],
        false,
        Color32::TRANSPARENT,
        stroke,
    ));
    painter.circle_filled(a, 3.5, crate::theme::ACCENT);
    painter.add(egui::Shape::convex_polygon(
        vec![z, z + vec2(-8.0 * dir, -5.0), z + vec2(-8.0 * dir, 5.0)],
        crate::theme::ACCENT,
        Stroke::NONE,
    ));
}
