//! Masks, layout grids, export settings and prototype [`EditOp`]s.

use serde::{Deserialize, Serialize};

use crate::edit::specs::color_val;
use crate::edit::variables::{self, VarValue};
use crate::edit::{GuidAlloc, Txn};
use crate::{Document, FigError, Guid, Obj, Val, intern};

use super::EditOp;
use super::compile_tree::ensure_exists;

/// How a mask layer masks the layers above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskKind {
    /// By the mask's opacity.
    Alpha,
    /// By the mask's shape, ignoring its fill.
    Outline,
    /// By the mask's brightness.
    Luminance,
}

/// A layout grid on a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "pattern", rename_all = "snake_case")]
pub enum GridSpec {
    /// A square grid of `size` cells.
    Grid {
        #[serde(default = "default_cell")]
        size: f64,
        #[serde(default)]
        hex: Option<String>,
        #[serde(default)]
        visible: Option<bool>,
    },
    Columns(StripeSpec),
    Rows(StripeSpec),
}

fn default_cell() -> f64 {
    10.0
}

/// Columns or rows of a layout grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StripeSpec {
    #[serde(default = "default_count")]
    pub count: u32,
    /// `min`, `center`, `stretch` (default) or `max`.
    #[serde(default)]
    pub align: Option<String>,
    #[serde(default)]
    pub gutter: Option<f64>,
    /// Margin (stretch) or offset (min, max).
    #[serde(default)]
    pub offset: Option<f64>,
    /// Column or row width (not used when stretching).
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub hex: Option<String>,
    #[serde(default)]
    pub visible: Option<bool>,
}

fn default_count() -> u32 {
    5
}

/// An export setting on a layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportSpec {
    /// `png`, `jpg`, `svg`, `pdf`, `mp4` or `gif`.
    pub format: String,
    /// Scale (`2` = @2x); or give `width` or `height` instead.
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub suffix: Option<String>,
    /// Figma's `contentsOnly` flag: ignore layers overlapping the selected layer. The local
    /// exporter preserves the value, but does not include those overlapping layers when false.
    #[serde(default)]
    pub contents_only: Option<bool>,
    /// The stored Figma `backgroundType` enum. Retained on edit, but only recorded by local export.
    #[serde(default)]
    pub background_type: Option<String>,
    /// Figma's `useAbsoluteBounds` flag keeps the text box for PNG, JPEG and SVG exports.
    /// `None` leaves the row's value.
    #[serde(default)]
    pub use_absolute_bounds: Option<bool>,
}

/// What starts a prototype reaction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Trigger {
    OnClick,
    OnHover,
    OnPress,
    OnDrag,
    MouseEnter,
    MouseLeave,
    MouseDown,
    MouseUp,
    /// After `ms` milliseconds on the screen.
    AfterTimeout {
        ms: f64,
    },
}

/// How a conditional compares its variable with its value. Equality works on any type; the
/// ordering comparisons need a number variable and a number value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Equals,
    NotEquals,
    LessThan,
    LessOrEqual,
    GreaterThan,
    GreaterOrEqual,
}

impl Comparison {
    /// The `expressionFunction` Figma stores for this comparison.
    pub fn expression_function(self) -> &'static str {
        match self {
            Self::Equals => "EQUALS",
            Self::NotEquals => "NOT_EQUAL",
            Self::LessThan => "LESS_THAN",
            Self::LessOrEqual => "LESS_THAN_OR_EQUAL",
            Self::GreaterThan => "GREATER_THAN",
            Self::GreaterOrEqual => "GREATER_THAN_OR_EQUAL",
        }
    }

    /// The comparison a stored `expressionFunction` names; `None` for any other function.
    pub fn from_expression_function(function: &str) -> Option<Self> {
        Some(match function {
            "EQUALS" => Self::Equals,
            "NOT_EQUAL" => Self::NotEquals,
            "LESS_THAN" => Self::LessThan,
            "LESS_THAN_OR_EQUAL" => Self::LessOrEqual,
            "GREATER_THAN" => Self::GreaterThan,
            "GREATER_THAN_OR_EQUAL" => Self::GreaterOrEqual,
            _ => return None,
        })
    }

    /// Whether this comparison orders numbers, so it needs a number variable and value.
    pub fn orders_numbers(self) -> bool {
        !matches!(self, Self::Equals | Self::NotEquals)
    }
}

/// The transition an action plays: its type, duration and easing, as a reaction's transition is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransitionSpec {
    /// Same names as [`ReactionSpec::transition`].
    #[serde(default)]
    pub transition: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub easing: Option<String>,
}

/// The most levels a condition may nest: an `and`, `or` or `not` inside another counts one more.
pub const MAX_CONDITION_DEPTH: usize = 4;

/// What a conditional tests: one comparison, or `and`, `or` and `not` of conditions (Figma's
/// `AND`, `OR` and `NOT`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Condition {
    /// A variable compared with a value as `comparison` says.
    Compare {
        #[serde(with = "crate::edit::guid_wire")]
        variable: Guid,
        comparison: Comparison,
        value: VarValue,
    },
    /// Holds when every condition holds; needs at least two.
    And { and: Vec<Condition> },
    /// Holds when any condition holds; needs at least two.
    Or { or: Vec<Condition> },
    /// Holds when its condition does not.
    Not { not: Box<Condition> },
}

/// What a prototype reaction does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Navigate {
        #[serde(with = "crate::edit::guid_wire")]
        to: Guid,
        /// Plays this transition instead of the reaction's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<TransitionSpec>,
    },
    Overlay {
        #[serde(with = "crate::edit::guid_wire")]
        to: Guid,
        /// Plays this transition instead of the reaction's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<TransitionSpec>,
    },
    /// Figma's "Swap overlay" (`SWAP`): replaces the open overlay with `to`.
    Swap {
        #[serde(with = "crate::edit::guid_wire")]
        to: Guid,
        /// Plays this transition instead of the reaction's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<TransitionSpec>,
    },
    /// Figma's "Change to" (`SWAP_STATE`): shows variant `to` in place of the component
    /// variant the layer is in.
    ChangeTo {
        #[serde(with = "crate::edit::guid_wire")]
        to: Guid,
        /// Plays this transition instead of the reaction's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<TransitionSpec>,
    },
    ScrollTo {
        #[serde(with = "crate::edit::guid_wire")]
        to: Guid,
        /// Plays this transition instead of the reaction's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<TransitionSpec>,
    },
    Back,
    Close,
    Url {
        url: String,
    },
    /// Figma's "Set variable" (`SET_VARIABLE`): sets `variable` to a literal of its type.
    SetVariable {
        #[serde(with = "crate::edit::guid_wire")]
        variable: Guid,
        value: VarValue,
    },
    /// Figma's "Set variable mode" (`SET_VARIABLE_MODE`): switches variable collection
    /// `collection` to its mode `mode`.
    SetVariableMode {
        #[serde(with = "crate::edit::guid_wire")]
        collection: Guid,
        #[serde(with = "crate::edit::guid_wire")]
        mode: Guid,
    },
    /// Figma's "Conditional" (`CONDITIONAL`): runs `then` when `condition` holds, else
    /// `otherwise`. A single comparison keeps the flat `variable`, `comparison`, `value` fields.
    Conditional {
        #[serde(flatten)]
        condition: Condition,
        then: Vec<Action>,
        #[serde(default)]
        otherwise: Vec<Action>,
    },
}

/// One prototype reaction: a trigger, an action and its transition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReactionSpec {
    pub trigger: Trigger,
    /// Run in order; a reaction has at least one. The older single `action` field is read too.
    #[serde(alias = "action", deserialize_with = "one_or_many")]
    pub actions: Vec<Action>,
    /// `instant` (default), `dissolve`, `smart_animate`, `move_in`, `push`, `slide_in`, …: any
    /// Figma transition name in snake case (`slide_from_left`, `push_from_right`, …).
    #[serde(default)]
    pub transition: Option<String>,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    /// `linear`, `ease_in`, `ease_out` (`out_cubic`), `ease_in_and_out` (`inout_cubic`), …
    #[serde(default)]
    pub easing: Option<String>,
}

/// Reads `actions` as a list, or as one action (the form before reactions took several).
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Action>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        Many(Vec<Action>),
        One(Box<Action>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::Many(all) => all,
        OneOrMany::One(one) => vec![*one],
    })
}

pub(super) fn compile_proto_op(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    op: &EditOp,
    layout_touched: &mut Vec<Guid>,
) -> Result<(), FigError> {
    match op {
        EditOp::SetMask { target, mask } => {
            let node = ensure_exists(doc, *target)?;
            let mut set = Obj::new();
            let mut unset = Vec::new();
            match mask {
                Some(kind) => {
                    set.insert("mask", Val::Bool(true));
                    let (t, outline) = match kind {
                        MaskKind::Alpha => ("ALPHA", false),
                        MaskKind::Outline => ("OUTLINE", true),
                        MaskKind::Luminance => ("LUMINANCE", false),
                    };
                    set.insert("maskType", Val::Enum(intern(t)));
                    set.insert("maskIsOutline", Val::Bool(outline));
                }
                None => {
                    set.insert("mask", Val::Bool(false));
                    for f in ["maskType", "maskIsOutline"] {
                        if node.data.get(f).is_some() {
                            unset.push(f.to_string());
                        }
                    }
                }
            }
            txn.modify(*target, set, unset);
            if let Some(p) = node.parent {
                layout_touched.push(p);
            }
        }
        EditOp::SetLayoutGrids { target, grids } => {
            let node = ensure_exists(doc, *target)?;
            if !matches!(node.kind.as_str(), "FRAME" | "SYMBOL" | "INSTANCE") {
                return Err(FigError::malformed(format!(
                    "{target} is {}; layout grids go on frames",
                    node.kind
                )));
            }
            let list = grids.iter().map(grid_val).collect::<Result<Vec<_>, _>>()?;
            let unset = drop_if(node.data.get("styleIdForGrid").is_some(), "styleIdForGrid");
            let mut set = Obj::new();
            set.insert("layoutGrids", Val::Arr(list));
            txn.modify(*target, set, unset);
        }
        EditOp::EditExportSetting {
            target,
            index,
            setting,
        } => {
            let mut rows = ensure_exists(doc, *target)?
                .data
                .get("exportSettings")
                .map_or_else(Vec::new, |list| list.items().to_vec());
            match setting {
                Some(spec) if *index == rows.len() => rows.push(export_val(spec)?),
                _ if *index >= rows.len() => {
                    return Err(FigError::malformed("export setting index out of range"));
                }
                None => {
                    rows.remove(*index);
                }
                Some(spec) => {
                    let row = &mut rows[*index];
                    let next = export_val(spec)?;
                    for key in ["imageType", "suffix", "backgroundType"] {
                        if let Some(v) = next.get(key) {
                            row.set(key, v.clone());
                        }
                    }
                    if spec.contents_only.is_some()
                        && let Some(v) = next.get("contentsOnly")
                    {
                        row.set("contentsOnly", v.clone());
                    }
                    if spec.use_absolute_bounds.is_some()
                        && let Some(v) = next.get("useAbsoluteBounds")
                    {
                        row.set("useAbsoluteBounds", v.clone());
                    }
                    let mut constraint = row
                        .get("constraint")
                        .cloned()
                        .unwrap_or_else(|| Val::Obj(Obj::new()));
                    for key in ["type", "value"] {
                        if let Some(v) = next.path(&["constraint", key]) {
                            constraint.set(key, v.clone());
                        }
                    }
                    row.set("constraint", constraint);
                }
            }
            txn.set_field(*target, "exportSettings", Val::Arr(rows));
        }
        EditOp::SetExportSettings { target, settings } => {
            ensure_exists(doc, *target)?;
            let list = settings
                .iter()
                .map(export_val)
                .collect::<Result<Vec<_>, _>>()?;
            txn.set_field(*target, "exportSettings", Val::Arr(list));
        }
        EditOp::SetReactions { target, reactions } => {
            ensure_exists(doc, *target)?;
            let mut list = Vec::with_capacity(reactions.len());
            for r in reactions {
                list.push(reaction_val(doc, alloc, r)?);
            }
            txn.set_field(*target, "prototypeInteractions", Val::Arr(list));
        }
        EditOp::SetFlowStart { frame, name } => {
            let node = ensure_exists(doc, *frame)?;
            let on_page = node
                .parent
                .and_then(|p| doc.node(p))
                .is_some_and(|p| p.kind == "CANVAS");
            if !on_page {
                return Err(FigError::malformed(format!(
                    "{frame}: a flow starts at a top-level frame"
                )));
            }
            match name {
                Some(n) => txn.set_field(
                    *frame,
                    "prototypeStartingPoint",
                    Val::Obj(Obj::from([("name", Val::Str(n.clone()))])),
                ),
                None => txn.unset_field(*frame, "prototypeStartingPoint"),
            }
        }
        EditOp::SetScrollBehavior {
            target,
            overflow,
            behavior,
        } => {
            ensure_exists(doc, *target)?;
            let mut set = Obj::new();
            if let Some(o) = overflow {
                set.insert(
                    "scrollDirection",
                    Val::Enum(intern(&o.to_ascii_uppercase())),
                );
            }
            if let Some(b) = behavior {
                let stored = match b.as_str() {
                    "scrolls" => "SCROLLS",
                    "fixed" => "FIXED_WHEN_CHILD_OF_SCROLLING_FRAME",
                    "sticky" => "STICKY_SCROLLS",
                    other => {
                        return Err(FigError::malformed(format!(
                            "unknown scroll behavior {other:?} (scrolls, fixed or sticky)"
                        )));
                    }
                };
                set.insert("scrollBehavior", Val::Enum(intern(stored)));
            }
            txn.modify(*target, set, Vec::new());
        }
        EditOp::SetOverlaySettings {
            target,
            position,
            close_on_click_outside,
        } => {
            let node = ensure_exists(doc, *target)?;
            if !matches!(node.kind.as_str(), "FRAME" | "SYMBOL" | "INSTANCE")
                || crate::edit::groups::is_group(node)
            {
                return Err(FigError::malformed("overlay settings require a frame"));
            }
            let mut set = Obj::new();
            if let Some(position) = position {
                let stored = match position.as_str() {
                    "center" => "CENTER",
                    "top_left" => "TOP_LEFT",
                    "top_center" => "TOP_CENTER",
                    "top_right" => "TOP_RIGHT",
                    "bottom_left" => "BOTTOM_LEFT",
                    "bottom_center" => "BOTTOM_CENTER",
                    "bottom_right" => "BOTTOM_RIGHT",
                    "manual" => "MANUAL",
                    other => {
                        return Err(FigError::malformed(format!(
                            "unknown overlay position {other:?}"
                        )));
                    }
                };
                set.insert("overlayPositionType", Val::Enum(intern(stored)));
            }
            if let Some(close) = close_on_click_outside {
                let value = if *close {
                    "CLOSE_ON_CLICK_OUTSIDE"
                } else {
                    "NONE"
                };
                set.insert("overlayBackgroundInteraction", Val::Enum(intern(value)));
            }
            txn.modify(*target, set, Vec::new());
        }
        _ => {
            return Err(FigError::malformed(
                "not a mask, grid, export or prototype op",
            ));
        }
    }
    Ok(())
}

fn drop_if(cond: bool, field: &str) -> Vec<String> {
    if cond {
        vec![field.to_string()]
    } else {
        Vec::new()
    }
}

fn nonneg(v: f64, what: &str) -> Result<Val, FigError> {
    if v.is_finite() && v >= 0.0 {
        Ok(Val::Float(v))
    } else {
        Err(FigError::malformed(format!(
            "{what} must be a finite, non-negative number"
        )))
    }
}

fn grid_val(g: &GridSpec) -> Result<Val, FigError> {
    // Figma's default grid colours: red at 10% (grid, columns) or 10% red rows.
    let default_hex = "#FF00001A";
    let mut o = Obj::new();
    match g {
        GridSpec::Grid { size, hex, visible } => {
            o.insert("type", Val::Enum(intern("STRETCH")));
            o.insert("axis", Val::Enum(intern("X")));
            o.insert("pattern", Val::Enum(intern("GRID")));
            o.insert("sectionSize", nonneg(*size, "grid size")?);
            o.insert("numSections", Val::Int(1));
            o.insert("offset", Val::Float(0.0));
            o.insert("gutterSize", Val::Float(0.0));
            o.insert("color", color_val(hex.as_deref().unwrap_or(default_hex))?);
            o.insert("visible", Val::Bool(visible.unwrap_or(true)));
        }
        GridSpec::Columns(s) | GridSpec::Rows(s) => {
            let axis = if matches!(g, GridSpec::Columns(_)) {
                "X"
            } else {
                "Y"
            };
            let align = s.align.as_deref().unwrap_or("stretch").to_ascii_uppercase();
            if !matches!(align.as_str(), "MIN" | "CENTER" | "STRETCH" | "MAX") {
                return Err(FigError::malformed(format!(
                    "unknown grid align {align:?} (min, center, stretch or max)"
                )));
            }
            o.insert("type", Val::Enum(intern(&align)));
            o.insert("axis", Val::Enum(intern(axis)));
            o.insert("pattern", Val::Enum(intern("STRIPES")));
            o.insert("numSections", Val::Int(i64::from(s.count.clamp(1, 1000))));
            o.insert("gutterSize", nonneg(s.gutter.unwrap_or(20.0), "gutter")?);
            o.insert("offset", nonneg(s.offset.unwrap_or(0.0), "offset")?);
            o.insert("sectionSize", nonneg(s.size.unwrap_or(0.0), "size")?);
            o.insert("color", color_val(s.hex.as_deref().unwrap_or(default_hex))?);
            o.insert("visible", Val::Bool(s.visible.unwrap_or(true)));
        }
    }
    Ok(Val::Obj(o))
}

fn export_val(e: &ExportSpec) -> Result<Val, FigError> {
    let fmt = match e.format.to_ascii_lowercase().as_str() {
        "png" => "PNG",
        "jpg" | "jpeg" => "JPEG",
        "svg" => "SVG",
        "pdf" => "PDF",
        "mp4" => "MP4",
        "gif" => "GIF",
        other => {
            return Err(FigError::malformed(format!(
                "unknown export format {other:?} (png, jpg, svg, pdf, mp4 or gif)"
            )));
        }
    };
    let (kind, value) = match (e.scale, e.width, e.height) {
        (Some(s), None, None) => ("CONTENT_SCALE", s),
        (None, Some(w), None) => ("CONTENT_WIDTH", w),
        (None, None, Some(h)) => ("CONTENT_HEIGHT", h),
        (None, None, None) => ("CONTENT_SCALE", 1.0),
        _ => {
            return Err(FigError::malformed(
                "give one of scale, width or height for an export",
            ));
        }
    };
    if !((value as f32).is_finite() && value as f32 > 0.0) {
        return Err(FigError::malformed("an export size must be positive"));
    }
    let mut row = Obj::from([
        ("suffix", Val::Str(e.suffix.clone().unwrap_or_default())),
        ("imageType", Val::Enum(intern(fmt))),
        (
            "constraint",
            Val::Obj(Obj::from([
                ("type", Val::Enum(intern(kind))),
                ("value", Val::Float(value)),
            ])),
        ),
        ("contentsOnly", Val::Bool(e.contents_only.unwrap_or(true))),
        (
            "useAbsoluteBounds",
            Val::Bool(e.use_absolute_bounds.unwrap_or(false)),
        ),
    ]);
    if let Some(background) = &e.background_type {
        let value = match background.as_str() {
            "SOLID" | "TRANSPARENT" | "GRID" => background.as_str(),
            other => {
                return Err(FigError::malformed(format!(
                    "unknown export background type {other:?}"
                )));
            }
        };
        row.insert("backgroundType", Val::Enum(intern(value)));
    }
    Ok(Val::Obj(row))
}

fn reaction_val(doc: &Document, alloc: &mut GuidAlloc, r: &ReactionSpec) -> Result<Val, FigError> {
    let mut event = Obj::new();
    let trigger = match &r.trigger {
        Trigger::OnClick => "ON_CLICK",
        Trigger::OnHover => "ON_HOVER",
        Trigger::OnPress => "ON_PRESS",
        Trigger::OnDrag => "DRAG",
        Trigger::MouseEnter => "MOUSE_ENTER",
        Trigger::MouseLeave => "MOUSE_LEAVE",
        Trigger::MouseDown => "MOUSE_DOWN",
        Trigger::MouseUp => "MOUSE_UP",
        Trigger::AfterTimeout { ms } => {
            if !(ms.is_finite() && *ms >= 0.0) {
                return Err(FigError::malformed("a timeout must be non-negative"));
            }
            event.insert("transitionTimeout", Val::Float(ms / 1000.0));
            "AFTER_TIMEOUT"
        }
    };
    event.insert("interactionType", Val::Enum(intern(trigger)));
    if r.actions.is_empty() {
        return Err(FigError::malformed("a reaction needs at least one action"));
    }
    let actions = r
        .actions
        .iter()
        .map(|a| action_val(doc, a, r))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Val::Obj(Obj::from([
        ("id", alloc.next_guid().to_val()),
        ("event", Val::Obj(event)),
        ("actions", Val::Arr(actions)),
        ("isDeleted", Val::Bool(false)),
        // Figma shows "Old state management in use" for an interaction without this.
        ("stateManagementVersion", Val::Int(1)),
    ])))
}

/// One stored action of a reaction; the reaction's transition applies to each.
fn action_val(doc: &Document, a: &Action, r: &ReactionSpec) -> Result<Val, FigError> {
    let mut action = Obj::new();
    let target = |to: &Guid| -> Result<Val, FigError> {
        doc.node(*to)
            .map(|_| to.to_val())
            .ok_or_else(|| FigError::malformed(format!("destination {to} does not exist")))
    };
    let (connection, navigation) = match a {
        Action::Navigate { to, .. } => {
            action.insert("transitionNodeID", target(to)?);
            ("INTERNAL_NODE", Some("NAVIGATE"))
        }
        Action::Overlay { to, .. } => {
            action.insert("transitionNodeID", target(to)?);
            ("INTERNAL_NODE", Some("OVERLAY"))
        }
        Action::Swap { to, .. } => {
            action.insert("transitionNodeID", target(to)?);
            ("INTERNAL_NODE", Some("SWAP"))
        }
        Action::ChangeTo { to, .. } => {
            action.insert("transitionNodeID", target(to)?);
            ("INTERNAL_NODE", Some("SWAP_STATE"))
        }
        Action::ScrollTo { to, .. } => {
            action.insert("transitionNodeID", target(to)?);
            ("INTERNAL_NODE", Some("SCROLL_TO"))
        }
        Action::Back => ("BACK", None),
        Action::Close => ("CLOSE", None),
        Action::Url { url } => {
            action.insert("connectionURL", Val::Str(url.clone()));
            ("URL", None)
        }
        Action::SetVariable { variable, value } => {
            if doc
                .decoded_schema()?
                .def("PrototypeAction")
                .and_then(|def| def.field("targetVariable"))
                .is_some()
            {
                action.insert(
                    "targetVariable",
                    Val::Obj(Obj::from([(
                        "id",
                        Val::Obj(Obj::from([("guid", variable.to_val())])),
                    )])),
                );
            } else {
                action.insert("targetVariableID", variable.to_val());
            }
            action.insert(
                "targetVariableData",
                variables::literal_data(doc, *variable, value)?,
            );
            ("SET_VARIABLE", None)
        }
        Action::SetVariableMode { collection, mode } => {
            variables::check_mode_of(doc, *collection, *mode)?;
            action.insert(
                "targetVariableSetID",
                Val::Obj(Obj::from([("guid", collection.to_val())])),
            );
            action.insert("targetVariableModeID", mode.to_val());
            ("SET_VARIABLE_MODE", None)
        }
        Action::Conditional {
            condition,
            then,
            otherwise,
        } => {
            let compound = !matches!(condition, Condition::Compare { .. });
            let condition = condition_val(doc, condition, 1)?;
            let branch = |list: &[Action]| -> Result<Val, FigError> {
                let list = list
                    .iter()
                    .map(|x| action_val(doc, x, r))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Val::Arr(list))
            };
            let mut branches = vec![Val::Obj(Obj::from([
                ("condition", condition),
                ("actions", branch(then)?),
            ]))];
            if compound || !otherwise.is_empty() {
                branches.push(Val::Obj(Obj::from([("actions", branch(otherwise)?)])));
            }
            action.insert("conditionalActions", Val::Arr(branches));
            ("CONDITIONAL", None)
        }
    };
    action.insert("connectionType", Val::Enum(intern(connection)));
    if let Some(n) = navigation {
        action.insert("navigationType", Val::Enum(intern(n)));
    }
    // What Figma's "Update" adds to a navigate or overlay action (it ships with the default
    // "reset scroll position").
    if matches!(navigation, Some("NAVIGATE" | "OVERLAY")) {
        action.insert("transitionResetScrollPosition", Val::Bool(true));
    }
    let own = a
        .transition()
        .cloned()
        .unwrap_or_else(|| reaction_transition(r));
    if carries_transition(a)
        || own.transition.is_some()
        || own.duration.is_some()
        || own.easing.is_some()
    {
        write_transition(&mut action, &own)?;
    }
    Ok(Val::Obj(action))
}

impl Action {
    /// The transition this action plays itself; `None` when it plays its reaction's, or when it
    /// cannot carry one.
    pub fn transition(&self) -> Option<&TransitionSpec> {
        match self {
            Action::Navigate { transition, .. }
            | Action::Overlay { transition, .. }
            | Action::Swap { transition, .. }
            | Action::ChangeTo { transition, .. }
            | Action::ScrollTo { transition, .. } => transition.as_ref(),
            _ => None,
        }
    }

    /// Sets the transition this action plays itself; does nothing to an action that cannot
    /// carry one.
    pub fn set_transition(&mut self, own: Option<TransitionSpec>) {
        if let Action::Navigate { transition, .. }
        | Action::Overlay { transition, .. }
        | Action::Swap { transition, .. }
        | Action::ChangeTo { transition, .. }
        | Action::ScrollTo { transition, .. } = self
        {
            *transition = own;
        }
    }
}

fn reaction_transition(r: &ReactionSpec) -> TransitionSpec {
    TransitionSpec {
        transition: r.transition.clone(),
        duration: r.duration,
        easing: r.easing.clone(),
    }
}

/// Writes a transition's type, duration and easing onto a stored action.
fn write_transition(action: &mut Obj, t: &TransitionSpec) -> Result<(), FigError> {
    let transition = t
        .transition
        .as_deref()
        .unwrap_or("instant")
        .to_ascii_uppercase();
    let transition = match transition.as_str() {
        "INSTANT" => "INSTANT_TRANSITION".to_string(),
        other => other.to_string(),
    };
    action.insert("transitionType", Val::Enum(intern(&transition)));
    if let Some(d) = t.duration {
        action.insert("transitionDuration", nonneg(d, "duration")?);
    }
    if let Some(e) = &t.easing {
        let easing = match e.to_ascii_lowercase().as_str() {
            "ease_in" => "IN_CUBIC".to_string(),
            "ease_out" => "OUT_CUBIC".to_string(),
            "ease_in_and_out" => "INOUT_CUBIC".to_string(),
            other => other.to_ascii_uppercase(),
        };
        action.insert("easingType", Val::Enum(intern(&easing)));
    }
    Ok(())
}

/// Whether an action can carry its own transition: the navigation-like ones.
fn carries_transition(a: &Action) -> bool {
    matches!(
        a,
        Action::Navigate { .. }
            | Action::Overlay { .. }
            | Action::Swap { .. }
            | Action::ChangeTo { .. }
            | Action::ScrollTo { .. }
    )
}

/// The transition a stored action plays, in the spec's names.
fn transition_of(a: &Val) -> TransitionSpec {
    TransitionSpec {
        transition: a.text("transitionType").map(|t| match t {
            "INSTANT_TRANSITION" => "instant".to_string(),
            other => other.to_ascii_lowercase(),
        }),
        duration: a.num("transitionDuration").map(f64::from),
        easing: a.text("easingType").map(|e| match e {
            "IN_CUBIC" => "ease_in".to_string(),
            "OUT_CUBIC" => "ease_out".to_string(),
            "INOUT_CUBIC" => "ease_in_and_out".to_string(),
            other => other.to_ascii_lowercase(),
        }),
    }
}

/// Clears the overrides equal to the reaction's transition, in these actions and their
/// conditional branches, so a reaction whose actions share one transition has none.
fn drop_shared_transitions(actions: &mut [Action], reaction: &TransitionSpec) {
    for action in actions {
        match action {
            Action::Navigate { transition, .. }
            | Action::Overlay { transition, .. }
            | Action::Swap { transition, .. }
            | Action::ChangeTo { transition, .. }
            | Action::ScrollTo { transition, .. } => {
                if transition.as_ref() == Some(reaction) {
                    *transition = None;
                }
            }
            Action::Conditional {
                then, otherwise, ..
            } => {
                drop_shared_transitions(then, reaction);
                drop_shared_transitions(otherwise, reaction);
            }
            _ => {}
        }
    }
}

/// The expression node of a condition `depth` levels deep: a comparison, or `and`, `or` or `not`
/// of conditions one level deeper. Past `MAX_CONDITION_DEPTH` it is refused, and an `and` or `or`
/// needs two conditions.
fn condition_val(doc: &Document, c: &Condition, depth: usize) -> Result<Val, FigError> {
    if depth > MAX_CONDITION_DEPTH {
        return Err(FigError::malformed(format!(
            "a condition nests more than {MAX_CONDITION_DEPTH} levels"
        )));
    }
    let (function, arguments) = match c {
        Condition::Compare {
            variable,
            comparison,
            value,
        } => {
            if comparison.orders_numbers() && !matches!(value, VarValue::Number(_)) {
                return Err(FigError::malformed(
                    "a conditional that orders values compares a number",
                ));
            }
            let literal = variables::literal_data(doc, *variable, value)?;
            let mut variable_arg = Val::Obj(Obj::from([(
                "value",
                Val::Obj(Obj::from([(
                    "alias",
                    Val::Obj(Obj::from([("guid", variable.to_val())])),
                )])),
            )]));
            // Figma tags the alias operands of nested comparisons with their resolved type.
            if depth > 1 {
                variable_arg.set("dataType", Val::Enum(intern("ALIAS")));
                if let Some(kind) = literal.get("resolvedDataType") {
                    variable_arg.set("resolvedDataType", kind.clone());
                }
            }
            (
                comparison.expression_function(),
                vec![variable_arg, literal],
            )
        }
        Condition::And { and: list } | Condition::Or { or: list } => {
            if list.len() < 2 {
                return Err(FigError::malformed(
                    "an and or an or needs at least two conditions",
                ));
            }
            let function = if matches!(c, Condition::And { .. }) {
                "AND"
            } else {
                "OR"
            };
            let nested = list
                .iter()
                .map(|x| condition_val(doc, x, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            (function, nested)
        }
        Condition::Not { not } => ("NOT", vec![condition_val(doc, not, depth + 1)?]),
    };
    let expression = Obj::from([
        ("expressionFunction", Val::Enum(intern(function))),
        ("expressionArguments", Val::Arr(arguments)),
    ]);
    Ok(Val::Obj(Obj::from([
        (
            "value",
            Val::Obj(Obj::from([("expressionValue", Val::Obj(expression))])),
        ),
        ("dataType", Val::Enum(intern("EXPRESSION"))),
        ("resolvedDataType", Val::Enum(intern("BOOLEAN"))),
    ])))
}

/// The condition a stored expression node `depth` levels deep says; `None` for one a condition
/// cannot say (a function it does not name, an `and` or `or` of fewer than two, or nesting past
/// `MAX_CONDITION_DEPTH`), so the conditional is left alone.
fn condition_of(doc: &Document, node: &Val, depth: usize) -> Option<Condition> {
    if depth > MAX_CONDITION_DEPTH {
        return None;
    }
    let expression = node.path(&["value", "expressionValue"])?;
    let function = expression.text("expressionFunction")?;
    let arguments = expression.get("expressionArguments")?.items();
    if let Some(comparison) = Comparison::from_expression_function(function) {
        let [lhs, rhs] = arguments else {
            return None;
        };
        let variable = lhs
            .path(&["value", "alias", "guid"])
            .and_then(Val::as_guid)?;
        let value = variables::value_of_literal(doc, variable, rhs)?;
        if comparison.orders_numbers() && !matches!(value, VarValue::Number(_)) {
            return None;
        }
        return Some(Condition::Compare {
            variable,
            comparison,
            value,
        });
    }
    let nested = |list: &[Val]| -> Option<Vec<Condition>> {
        list.iter()
            .map(|x| condition_of(doc, x, depth + 1))
            .collect()
    };
    Some(match (function, arguments) {
        ("AND", list) if list.len() >= 2 => Condition::And { and: nested(list)? },
        ("OR", list) if list.len() >= 2 => Condition::Or { or: nested(list)? },
        ("NOT", [inner]) => Condition::Not {
            not: Box::new(condition_of(doc, inner, depth + 1)?),
        },
        _ => return None,
    })
}

/// The layer's prototype reactions as specs, for editing; `None` when one of them holds
/// something a spec cannot say (an unknown trigger or action, or a conditional that writing its
/// spec back would not reproduce), so an editor shows them without rewriting (and losing) any.
pub fn reactions_of(doc: &Document, node: Guid) -> Option<Vec<ReactionSpec>> {
    let data = &doc.node(node)?.data;
    let mut out = Vec::new();
    for r in data
        .get("prototypeInteractions")
        .map(Val::items)
        .unwrap_or_default()
    {
        if r.flag("isDeleted") == Some(true) {
            continue;
        }
        let event = r.get("event")?;
        let trigger = match event.text("interactionType")? {
            "ON_CLICK" => Trigger::OnClick,
            "ON_HOVER" => Trigger::OnHover,
            "ON_PRESS" => Trigger::OnPress,
            "DRAG" => Trigger::OnDrag,
            "MOUSE_ENTER" => Trigger::MouseEnter,
            "MOUSE_LEAVE" => Trigger::MouseLeave,
            "MOUSE_DOWN" => Trigger::MouseDown,
            "MOUSE_UP" => Trigger::MouseUp,
            "AFTER_TIMEOUT" => Trigger::AfterTimeout {
                ms: f64::from(event.num("transitionTimeout").unwrap_or(0.0)) * 1000.0,
            },
            _ => return None,
        };
        // The reaction's transition is its first action's. An action that plays another one
        // carries it as its own override (see `TransitionSpec`).
        let stored = r.get("actions")?.items();
        let [first, ..] = stored else {
            return None;
        };
        let actions = actions_of(doc, stored)?;
        let reaction = transition_of(first);
        let mut spec = ReactionSpec {
            trigger,
            actions,
            transition: reaction.transition.clone(),
            duration: reaction.duration,
            easing: reaction.easing.clone(),
        };
        drop_shared_transitions(&mut spec.actions, &reaction);
        for (s, action) in stored.iter().zip(&spec.actions) {
            // A conditional is listed only when its spec writes back the stored value unchanged,
            // so an edit of another action of the layer leaves it as it is.
            if matches!(action, Action::Conditional { .. }) {
                if action_val(doc, action, &spec).ok()? != *s {
                    return None;
                }
            } else if !carries_transition(action)
                && s.text("transitionType").is_some()
                && transition_of(s) != reaction
            {
                // Writing the spec back would give this action the reaction's transition.
                return None;
            }
        }
        out.push(spec);
    }
    Some(out)
}

/// The specs of stored actions, in order; `None` when one of them is not a spec.
fn actions_of(doc: &Document, stored: &[Val]) -> Option<Vec<Action>> {
    stored.iter().map(|s| action_of(doc, s)).collect()
}

/// The spec of one stored action; `None` for one a spec cannot say (media or animation action,
/// or a navigation without its destination), so the reaction is left alone.
fn action_of(doc: &Document, a: &Val) -> Option<Action> {
    let to = || a.get("transitionNodeID").and_then(Val::as_guid);
    Some(
        match (a.text("connectionType")?, a.text("navigationType")) {
            ("INTERNAL_NODE", Some("NAVIGATE")) => Action::Navigate {
                to: to()?,
                transition: Some(transition_of(a)),
            },
            ("INTERNAL_NODE", Some("OVERLAY")) => Action::Overlay {
                to: to()?,
                transition: Some(transition_of(a)),
            },
            ("INTERNAL_NODE", Some("SWAP")) => Action::Swap {
                to: to()?,
                transition: Some(transition_of(a)),
            },
            ("INTERNAL_NODE", Some("SWAP_STATE")) => Action::ChangeTo {
                to: to()?,
                transition: Some(transition_of(a)),
            },
            ("INTERNAL_NODE", Some("SCROLL_TO")) => Action::ScrollTo {
                to: to()?,
                transition: Some(transition_of(a)),
            },
            ("BACK", _) => Action::Back,
            ("CLOSE", _) => Action::Close,
            ("URL", _) => Action::Url {
                url: a.text("connectionURL").unwrap_or("").to_string(),
            },
            ("SET_VARIABLE", _) => {
                if a.path(&["targetVariable", "nodeFieldAlias"]).is_some() {
                    return None;
                }
                let variable = a
                    .get("targetVariableID")
                    .or_else(|| a.path(&["targetVariable", "id", "guid"]))
                    .and_then(Val::as_guid)?;
                let value =
                    variables::value_of_literal(doc, variable, a.get("targetVariableData")?)?;
                Action::SetVariable { variable, value }
            }
            ("SET_VARIABLE_MODE", _) => Action::SetVariableMode {
                collection: a
                    .path(&["targetVariableSetID", "guid"])
                    .and_then(Val::as_guid)?,
                mode: a.get("targetVariableModeID").and_then(Val::as_guid)?,
            },
            ("CONDITIONAL", _) => conditional_of(doc, a)?,
            _ => return None,
        },
    )
}

/// The spec of a conditional: its first branch holds a condition it can say (see `condition_of`),
/// and a second branch, if any, has no condition.
fn conditional_of(doc: &Document, a: &Val) -> Option<Action> {
    let (then, otherwise) = match a.get("conditionalActions")?.items() {
        [then] => (then, None),
        [then, otherwise] if otherwise.get("condition").is_none() => (then, Some(otherwise)),
        _ => return None,
    };
    let condition = condition_of(doc, then.get("condition")?, 1)?;
    Some(Action::Conditional {
        condition,
        then: actions_of(doc, then.get("actions")?.items())?,
        otherwise: match otherwise {
            Some(branch) => actions_of(doc, branch.get("actions")?.items())?,
            None => Vec::new(),
        },
    })
}
