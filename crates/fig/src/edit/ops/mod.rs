//! Unified semantic [`EditOp`] types and batch execution engine shared by the GUI editor, CLI,
//! and MCP.
//!
//! Every [`EditOp`] compiles against a staged copy of the document, runs the Auto-Layout &
//! geometry derive pass on affected ancestor containers at the end of the batch, validates all
//! resulting patches against the file's Kiwi schema, and commits as a single atomic [`Txn`] in
//! [`History`].

mod batch;
mod compile_annotations;
mod compile_arrange;
mod compile_components;
mod compile_design;
mod compile_motion;
mod compile_props;
mod compile_proto;
mod compile_style;
mod compile_tree;

pub use crate::edit::component_props::PropKind as ComponentPropKind;
pub use crate::edit::guid_wire;
pub use crate::edit::specs::{
    EffectPatch, EffectSpec, GradientHandle, GradientKind, HandleMove, ImageScale, PaintPatch,
    PaintSlot, PaintSpec, PatternAlignment, PatternTileType, StopSpec, TextLength, TypographyExtra,
};
pub use crate::edit::styles::StyleKind;
pub use crate::edit::variables::{BindField, CodePlatform, VarScope, VarType, VarValue};
pub(crate) use batch::merge_step_into_batch;
pub use batch::{
    describe_edit_ops_markdown, execute_edit_ops, execute_import_image, execute_paste_html,
};
pub use compile_annotations::{AnnotationColor, AnnotationSide};
pub use compile_arrange::{AlignEdge, AlignTo, Axis, Pivot, ZOrder};
pub use compile_style::set_paint_image;

use serde::{Deserialize, Serialize};

use crate::Guid;
use crate::edit::component_props::PropKind;
use crate::edit::instances::ComponentPropVal;
use crate::edit::text_runs::TextStyleRunPatch;
use crate::edit::vector_net::{BooleanOp, VectorNetwork};
pub use crate::edit::vector_ops::VectorEdit;
pub use compile_proto::{
    Action, Comparison, Condition, ExportSpec, GridSpec, MAX_CONDITION_DEPTH, MaskKind,
    ReactionSpec, StripeSpec, TransitionSpec, Trigger, reactions_of,
};

/// Complete, self-describing semantic edit operation across all Figma capabilities.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    /// Creates a parametric shape or container (`FRAME`, `SECTION`, `GROUP`,
    /// `ROUNDED_RECTANGLE`/`RECTANGLE`, `ELLIPSE`, `LINE`, `REGULAR_POLYGON`, `STAR`).
    CreateShape {
        #[serde(default, with = "guid_wire::opt")]
        id: Option<Guid>,
        kind: String,
        #[serde(with = "guid_wire")]
        parent: Guid,
        #[serde(default)]
        name: Option<String>,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        #[serde(default)]
        corner_radius: f32,
        #[serde(default)]
        fill_hex: Option<String>,
        #[serde(default)]
        count: Option<u32>,
        #[serde(default)]
        star_inner_scale: Option<f32>,
    },
    /// Creates a new `TEXT` layer.
    CreateText {
        #[serde(default, with = "guid_wire::opt")]
        id: Option<Guid>,
        #[serde(with = "guid_wire")]
        parent: Guid,
        x: f64,
        y: f64,
        characters: String,
        #[serde(default = "default_font_family")]
        font_family: String,
        #[serde(default = "default_font_style")]
        font_style: String,
        #[serde(default = "default_font_size")]
        font_size: f64,
        #[serde(default = "default_black_hex")]
        fill_hex: String,
    },
    /// Creates a new `CANVAS` page.
    CreatePage {
        #[serde(default, with = "guid_wire::opt")]
        id: Option<Guid>,
        name: String,
    },
    /// Deletes a node and all of its descendants.
    DeleteNode {
        #[serde(with = "guid_wire")]
        target: Guid,
    },
    /// Duplicates a node subtree under the same parent with an optional `(dx, dy)` offset.
    DuplicateNode {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default = "default_dup_dx")]
        dx: f64,
        #[serde(default = "default_dup_dy")]
        dy: f64,
    },
    /// Renames a node (`name`).
    Rename {
        #[serde(with = "guid_wire")]
        target: Guid,
        name: String,
    },
    /// Sets `visible` and/or `locked` and/or `opacity` and/or `blend_mode`.
    SetLayerProps {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
        #[serde(default)]
        opacity: Option<f64>,
        #[serde(default)]
        blend_mode: Option<String>,
        #[serde(default)]
        clip_content: Option<bool>,
        /// Keep the width-to-height ratio when resizing (Figma's aspect lock).
        #[serde(default)]
        proportions_locked: Option<bool>,
    },
    /// Moves a node to `(x, y)` in parent space (or translates by `(dx, dy)` when `relative`).
    Move {
        #[serde(with = "guid_wire")]
        target: Guid,
        x: f64,
        y: f64,
        #[serde(default)]
        relative: bool,
    },
    /// Resizes a node to `(width, height)`, propagating child constraints (`MIN`/`CENTER`/`MAX`/`STRETCH`/`SCALE`).
    Resize {
        #[serde(with = "guid_wire")]
        target: Guid,
        width: f64,
        height: f64,
    },
    /// Sets rotation in degrees about `pivot` (default `top_left`: keeps the `(m02, m12)`
    /// translation; `center`: keeps the layer's centre in place).
    Rotate {
        #[serde(with = "guid_wire")]
        target: Guid,
        degrees: f64,
        #[serde(default)]
        pivot: Pivot,
    },
    /// Wraps sibling layers in a new group (a resize-to-fit frame) at the topmost one's place.
    Group {
        #[serde(with = "guid_wire::vec")]
        targets: Vec<Guid>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Wraps sibling layers in a new frame sized to them.
    FrameSelection {
        #[serde(with = "guid_wire::vec")]
        targets: Vec<Guid>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Moves a group's children to its parent (keeping page positions and order) and deletes it.
    Ungroup {
        #[serde(with = "guid_wire")]
        target: Guid,
    },
    /// Aligns layers on an edge or centre line of their union (or of each one's parent).
    Align {
        #[serde(with = "guid_wire::vec")]
        targets: Vec<Guid>,
        edge: AlignEdge,
        #[serde(default)]
        to: AlignTo,
    },
    /// Spaces layers evenly along an axis (`spacing` = a fixed gap instead).
    Distribute {
        #[serde(with = "guid_wire::vec")]
        targets: Vec<Guid>,
        axis: Axis,
        #[serde(default)]
        spacing: Option<f64>,
    },
    /// Mirrors a layer about its own centre line.
    Flip {
        #[serde(with = "guid_wire")]
        target: Guid,
        axis: Axis,
    },
    /// Moves a layer to the front, back, one step forward or one step backward among its siblings.
    Reorder {
        #[serde(with = "guid_wire")]
        target: Guid,
        to: ZOrder,
    },
    /// Reparents and/or reorders `target` under `new_parent` at `index` (`None` = append/topmost).
    /// With `keep_position` the layer stays where it is on the page (its transform is
    /// re-expressed in the new parent), as dragging in the layers panel does.
    Reparent {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(with = "guid_wire")]
        new_parent: Guid,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default)]
        keep_position: bool,
    },
    /// Sets uniform or per-corner radii `[tl, tr, br, bl]` and optional squircle `smoothing` (`0..=1`).
    SetCornerRadii {
        #[serde(with = "guid_wire")]
        target: Guid,
        radii: [f32; 4],
        #[serde(default)]
        smoothing: Option<f32>,
    },
    /// Configures `horizontalConstraint` and/or `verticalConstraint` (`MIN`, `CENTER`, `MAX`, `STRETCH`, `SCALE`).
    SetConstraints {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        horizontal: Option<String>,
        #[serde(default)]
        vertical: Option<String>,
    },
    /// Configures Auto-Layout on a container (`NONE`, `HORIZONTAL`, `VERTICAL`, `GRID`).
    SetAutoLayout {
        #[serde(with = "guid_wire")]
        target: Guid,
        mode: String,
        #[serde(default)]
        spacing: Option<f64>,
        #[serde(default)]
        counter_spacing: Option<f64>,
        #[serde(default)]
        padding: Option<[f64; 4]>, // [top, right, bottom, left]
        #[serde(default)]
        primary_sizing: Option<String>, // FIXED | HUG (mapped to RESIZE_TO_FIT_WITH_IMPLICIT_SIZE)
        #[serde(default)]
        counter_sizing: Option<String>,
        #[serde(default)]
        primary_align: Option<String>, // MIN | CENTER | MAX | SPACE_BETWEEN
        #[serde(default)]
        counter_align: Option<String>, // MIN | CENTER | MAX | BASELINE
        #[serde(default)]
        wrap: Option<bool>,
    },
    /// Configures child sizing inside an Auto-Layout parent (`FIXED`, `FILL`, `ABSOLUTE`).
    /// `min_size` / `max_size` are `[width, height]`; a `null` axis clears that bound.
    SetAutoLayoutChild {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        primary_fill: Option<bool>,
        #[serde(default)]
        counter_stretch: Option<bool>,
        #[serde(default)]
        positioning: Option<String>, // AUTO | ABSOLUTE
        #[serde(default)]
        min_size: Option<[Option<f64>; 2]>,
        #[serde(default)]
        max_size: Option<[Option<f64>; 2]>,
    },
    /// Sets a grid child's one-based explicit cell, spans and alignment. Omitted axes are preserved.
    SetAutoLayoutGridChild {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        column: Option<u32>,
        #[serde(default)]
        row: Option<u32>,
        #[serde(default)]
        column_span: Option<u32>,
        #[serde(default)]
        row_span: Option<u32>,
        #[serde(default)]
        align_horizontal: Option<String>,
        #[serde(default)]
        align_vertical: Option<String>,
    },
    /// Sets one `GRID` column (`COLUMN`) or row (`ROW`) track's sizing, keyed by its anchor child:
    /// the first child placed in that track. `sizing` is `FIXED` (`value` in px), `FLEX` (`value` is
    /// the weight of Figma's "Fill") or `HUG`; `value` is non-negative and ignored for `HUG`.
    SetAutoLayoutGridTrack {
        #[serde(with = "guid_wire")]
        target: Guid,
        axis: String,
        sizing: String,
        #[serde(default)]
        value: f64,
    },
    /// Replaces solid fill colour (`#RRGGBB` / `#RRGGBBAA`), or clears fills when `hex` is `None`.
    SetSolidFill {
        #[serde(with = "guid_wire")]
        target: Guid,
        hex: Option<String>,
    },
    /// Sets an `IMAGE` fill referencing an imported 40-hex SHA-1 image hash.
    SetImageFill {
        #[serde(with = "guid_wire")]
        target: Guid,
        sha1_hex: String,
        #[serde(default = "default_scale_fill")]
        scale_mode: String,
        #[serde(default = "default_one")]
        opacity: f64,
    },
    /// Sets stroke colour, weight, and alignment (`INSIDE`, `CENTER`, `OUTSIDE`).
    SetStroke {
        #[serde(with = "guid_wire")]
        target: Guid,
        hex: Option<String>,
        #[serde(default)]
        weight: Option<f64>,
        #[serde(default)]
        align: Option<String>,
    },
    /// Replaces the effect list: with `effects` when given, else with the shorthand shadow
    /// and/or blur (no fields clears the list).
    SetEffects {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        drop_shadow: Option<ShadowSpec>,
        #[serde(default)]
        blur_radius: Option<f64>,
        #[serde(default)]
        background_blur: bool,
        #[serde(default)]
        effects: Option<Vec<EffectSpec>>,
    },
    /// Inserts an effect at `index` (default: the end).
    AddEffect {
        #[serde(with = "guid_wire")]
        target: Guid,
        effect: EffectSpec,
        #[serde(default)]
        index: Option<usize>,
    },
    /// Changes fields of the effect at `index`, keeping the others.
    UpdateEffect {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
        patch: EffectPatch,
    },
    /// Removes the effect at `index`.
    RemoveEffect {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
    },
    /// Moves the effect at `from` to `to`.
    MoveEffect {
        #[serde(with = "guid_wire")]
        target: Guid,
        from: usize,
        to: usize,
    },
    /// Replaces a fill or stroke paint list (solid, gradient and image paints). Detaches a
    /// bound paint style, as editing the list does in Figma.
    SetPaints {
        #[serde(with = "guid_wire")]
        target: Guid,
        slot: PaintSlot,
        paints: Vec<PaintSpec>,
    },
    /// Inserts a paint at `index` (default: the end, which Figma draws on top).
    AddPaint {
        #[serde(with = "guid_wire")]
        target: Guid,
        slot: PaintSlot,
        paint: PaintSpec,
        #[serde(default)]
        index: Option<usize>,
    },
    /// Changes fields of the paint at `index`, keeping the others.
    UpdatePaint {
        #[serde(with = "guid_wire")]
        target: Guid,
        slot: PaintSlot,
        index: usize,
        patch: PaintPatch,
    },
    /// Edits a literal boolean default on a custom fill's code component.
    SetShaderBoolDefault {
        #[serde(with = "guid_wire")]
        component: Guid,
        #[serde(with = "guid_wire")]
        prop: Guid,
        value: bool,
    },
    /// Edits a literal color assignment already stored on a custom fill.
    SetShaderFillColor {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
        #[serde(with = "guid_wire")]
        prop: Guid,
        #[serde(default)]
        hex: Option<String>,
        #[serde(default)]
        opacity: Option<f64>,
    },
    /// Edits a literal slider number assignment already stored on a custom fill. The value
    /// must lie within the definition's literal `min..=max`.
    SetShaderFillNumber {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
        #[serde(with = "guid_wire")]
        prop: Guid,
        value: f64,
    },
    /// Edits a literal circle-point assignment already stored on a custom fill. It writes only
    /// `varValue` (the value Figma and the shader runtime read) and leaves a legacy `value`
    /// copy untouched. The radius must lie within the definition's literal bounds.
    SetShaderFillCirclePoint {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
        #[serde(with = "guid_wire")]
        prop: Guid,
        center_x: f64,
        center_y: f64,
        radius: f64,
        angle: f64,
    },
    /// Picks one of the options of a numeric select assignment already stored on a custom
    /// fill. The value must be one of the definition's literal option values.
    SetShaderFillSelect {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
        #[serde(with = "guid_wire")]
        prop: Guid,
        value: f64,
    },
    /// Removes the paint at `index`.
    RemovePaint {
        #[serde(with = "guid_wire")]
        target: Guid,
        slot: PaintSlot,
        index: usize,
    },
    /// Moves the paint at `from` to `to`.
    MovePaint {
        #[serde(with = "guid_wire")]
        target: Guid,
        slot: PaintSlot,
        from: usize,
        to: usize,
    },
    /// Sets or clears the brush applied to an open vector or line stroke.
    SetStrokeBrush {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default, with = "guid_wire::opt")]
        brush_guid: Option<Guid>,
    },
    /// Sets the type of an existing brush definition.
    SetBrushType {
        #[serde(with = "guid_wire")]
        target: Guid,
        brush_type: String,
    },
    /// Updates scatter settings on an existing brush definition.
    SetScatterStrokeSettings {
        #[serde(with = "guid_wire")]
        target: Guid,
        gap: f64,
        wiggle: f64,
        angular_jitter: f64,
        rotation: f64,
        size_jitter: f64,
    },
    /// Sets stroke weight, position, caps, joins, miter limit, dashes (empty list = solid) and
    /// per-side weights `[top, right, bottom, left]`.
    SetStrokeStyle {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        weight: Option<f64>,
        #[serde(default)]
        align: Option<String>,
        #[serde(default)]
        cap: Option<String>,
        #[serde(default)]
        join: Option<String>,
        #[serde(default)]
        miter_limit: Option<f64>,
        #[serde(default)]
        dashes: Option<Vec<f64>>,
        #[serde(default)]
        sides: Option<[f64; 4]>,
    },
    /// Replaces the entire string of a `TEXT` layer (or an inner `TEXT` override when `instance` is set).
    SetText {
        #[serde(with = "guid_wire")]
        target: Guid,
        characters: String,
    },
    /// Splices UTF-16 characters in a `TEXT` layer while preserving mixed style runs.
    SpliceText {
        #[serde(with = "guid_wire")]
        target: Guid,
        utf16_start: usize,
        utf16_delete_len: usize,
        insert: String,
    },
    /// Applies rich typography overrides to a UTF-16 substring `[utf16_start..utf16_end]`.
    StyleTextRange {
        #[serde(with = "guid_wire")]
        target: Guid,
        utf16_start: usize,
        utf16_end: usize,
        style: TextStyleRunPatch,
    },
    /// Sets top-level typography properties (`font_family`, `font_style`, `font_size`, `align_horizontal`, `auto_resize`).
    SetTypography {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        font_family: Option<String>,
        #[serde(default)]
        font_style: Option<String>,
        #[serde(default)]
        font_size: Option<f64>,
        #[serde(default)]
        align_horizontal: Option<String>,
        #[serde(default)]
        auto_resize: Option<String>,
        /// Line height, letter and paragraph spacing, vertical align, decoration, case and
        /// truncation for the whole text (each removes that setting from the character runs).
        #[serde(flatten, default)]
        extra: TypographyExtra,
    },
    /// Sets an override on a descendant inside an `INSTANCE` (`override_path` of `overrideKey` GUIDs).
    SetInstanceOverride {
        #[serde(with = "guid_wire")]
        instance: Guid,
        #[serde(default, with = "guid_wire::vec")]
        override_path: Vec<Guid>,
        #[serde(default)]
        characters: Option<String>,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        fill_hex: Option<String>,
        #[serde(default)]
        opacity: Option<f64>,
        /// Any other overridable fields, in the `patch_raw` value form (checked against the
        /// file's schema; structural fields such as `transform` or `parentIndex` are refused).
        #[serde(default)]
        fields: Option<serde_json::Map<String, serde_json::Value>>,
    },
    /// Adds a `BOOL`, `TEXT`, `INSTANCE_SWAP` or `SLOT` property to a component (or its variant
    /// set). `default` is required except for a `SLOT`, which takes none. Its id is reported in
    /// `created_ids`.
    AddComponentProp {
        #[serde(with = "guid_wire")]
        component: Guid,
        name: String,
        kind: PropKind,
        #[serde(default)]
        default: Option<ComponentPropVal>,
    },
    /// Renames a component property and/or changes its default (`prop`: name or id).
    EditComponentProp {
        #[serde(with = "guid_wire")]
        component: Guid,
        prop: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        default: Option<ComponentPropVal>,
    },
    /// Removes a component property with its layer bindings and instance assignments.
    RemoveComponentProp {
        #[serde(with = "guid_wire")]
        component: Guid,
        prop: String,
    },
    /// Binds a layer inside a component to one of its properties: a `BOOL` drives visibility,
    /// a `TEXT` the characters (TEXT layers), an `INSTANCE_SWAP` the swapped component
    /// (instances).
    BindComponentProp {
        #[serde(with = "guid_wire")]
        node: Guid,
        prop: String,
    },
    /// Removes a layer's binding of the given kind.
    UnbindComponentProp {
        #[serde(with = "guid_wire")]
        node: Guid,
        kind: PropKind,
    },
    /// Combines sibling components into a variant set. Names like `Size=Large, State=Hover`
    /// become properties; a plain name becomes `Property 1=<name>`.
    CombineAsVariants {
        #[serde(with = "guid_wire::vec")]
        components: Vec<Guid>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Adds a copy of variant `from` to its set with a new value for the first property.
    AddVariant {
        #[serde(with = "guid_wire")]
        from: Guid,
    },
    /// Resets overrides on an `INSTANCE` (all, one path, or one field).
    ResetInstanceOverride {
        #[serde(with = "guid_wire")]
        instance: Guid,
        #[serde(default, with = "guid_wire::opt_vec")]
        override_path: Option<Vec<Guid>>,
        #[serde(default)]
        field: Option<String>,
    },
    /// Sets a component property (`BOOL`, `TEXT`, `NUMBER`, `INSTANCE_SWAP`, or `SLOT`) on an `INSTANCE`.
    SetComponentProp {
        #[serde(with = "guid_wire")]
        instance: Guid,
        prop: String,
        #[serde(flatten)]
        val: ComponentPropVal,
    },
    /// Creates the content frame of a `SLOT` property on an `INSTANCE` (on the internal-only canvas)
    /// and fills the slot with it; `component` places an instance of that component in the frame.
    /// One edit; the new frame is the created id.
    CreateSlotContent {
        #[serde(with = "guid_wire")]
        instance: Guid,
        prop: String,
        #[serde(default, with = "guid_wire::opt")]
        component: Option<Guid>,
    },
    /// Sets the preferred components of an `INSTANCE_SWAP` property (`values` empty clears them).
    /// Each must be a local component or set with a library key.
    SetPreferredValues {
        #[serde(with = "guid_wire")]
        component: Guid,
        prop: String,
        #[serde(with = "guid_wire::vec")]
        values: Vec<Guid>,
    },
    /// Switches an `INSTANCE` to another variant in its `STATE_GROUP` by `("Property", "Value")` pairs.
    SwitchVariant {
        #[serde(with = "guid_wire")]
        instance: Guid,
        variants: Vec<(String, String)>,
    },
    /// Swaps an `INSTANCE`'s master `SYMBOL`.
    SwapInstance {
        #[serde(with = "guid_wire")]
        instance: Guid,
        #[serde(with = "guid_wire")]
        symbol: Guid,
    },
    /// Detaches an `INSTANCE` into a standalone `FRAME` subtree.
    DetachInstance {
        #[serde(with = "guid_wire")]
        instance: Guid,
    },
    /// Converts a `FRAME` into a `SYMBOL` component, or instantiates an existing `SYMBOL`.
    CreateComponent {
        #[serde(with = "guid_wire")]
        frame: Guid,
    },
    InstantiateComponent {
        #[serde(with = "guid_wire")]
        symbol: Guid,
        #[serde(with = "guid_wire")]
        parent: Guid,
        x: f64,
        y: f64,
    },
    /// Creates or binds a local style (`fill`, `stroke`, `text`, `effect`, `grid`).
    BindStyle {
        #[serde(with = "guid_wire")]
        target: Guid,
        slot: String,
        #[serde(default, with = "guid_wire::opt")]
        style: Option<Guid>,
    },
    CreateFillStyle {
        name: String,
        hex: String,
    },
    /// Binds a `COLOR` variable to a paint, sets explicit container mode, or updates a variable's mode value.
    BindPaintVariable {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default = "default_fill_paints")]
        field: String,
        #[serde(default)]
        paint_index: usize,
        #[serde(default, with = "guid_wire::opt")]
        variable: Option<Guid>,
    },
    /// Binds a `COLOR` variable to one gradient stop (`stopsVar`), or unbinds it.
    BindStopVariable {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default = "default_fill_paints")]
        field: String,
        #[serde(default)]
        paint_index: usize,
        #[serde(default)]
        stop_index: usize,
        #[serde(default, with = "guid_wire::opt")]
        variable: Option<Guid>,
    },
    SetVariableMode {
        #[serde(with = "guid_wire")]
        container: Guid,
        #[serde(with = "guid_wire")]
        collection: Guid,
        #[serde(default, with = "guid_wire::opt")]
        mode: Option<Guid>,
    },
    SetVariableColor {
        #[serde(with = "guid_wire")]
        variable: Guid,
        #[serde(with = "guid_wire")]
        mode: Guid,
        hex: String,
    },
    /// Replaces a `VECTOR` node's `vectorNetworkBlob` (and rebuilds its `fillGeometry`).
    SetVectorNetwork {
        #[serde(with = "guid_wire")]
        target: Guid,
        network: VectorNetwork,
    },
    /// Wraps two or more sibling layers in a live `BOOLEAN_OPERATION` (`Union`, `Subtract` =
    /// the bottom layer minus the rest, `Intersect`, `Exclude`). Its result is recomputed
    /// whenever an operand changes; paints come from the bottom operand. The wire form also
    /// accepts the legacy pair `{ a, b }` as `targets: [a, b]`.
    #[serde(deserialize_with = "boolean_combine_wire")]
    BooleanCombine {
        operation: BooleanOp,
        #[serde(with = "guid_wire::vec")]
        targets: Vec<Guid>,
        #[serde(default)]
        name: Option<String>,
        /// Keep `targets` in the given order (bottom first) instead of z order; set by `{ a, b }`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ordered: bool,
    },
    /// Turns a rectangle, ellipse, polygon, star or line into an editable vector in place.
    ConvertToVector {
        #[serde(with = "guid_wire")]
        target: Guid,
    },
    /// Merges sibling layers into one vector of their combined fill area (bottom layer's paints).
    Flatten {
        #[serde(with = "guid_wire::vec")]
        targets: Vec<Guid>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Merges selected arrangement regions induced by one to eight sibling outlines into one
    /// editable vector; each region index comes from the deterministic `shape_builder_regions`
    /// ordering. Invalid indices, empty selections and non-sibling or duplicate targets fail
    /// atomically. The new vector inherits the bottom sibling's appearance and replaces all
    /// target subtrees at the topmost sibling's z position.
    ShapeBuilder {
        #[serde(with = "guid_wire::vec")]
        targets: Vec<Guid>,
        regions: Vec<usize>,
    },
    /// Turns a layer's stroke into a filled vector just above it; the layer loses its stroke
    /// (and is removed when nothing visible is left).
    OutlineStroke {
        #[serde(with = "guid_wire")]
        target: Guid,
    },
    /// Edits a vector's network vertex by vertex (coordinates in the network's own space).
    EditVectorNetwork {
        #[serde(with = "guid_wire")]
        target: Guid,
        edits: Vec<VectorEdit>,
    },
    /// Replaces the explicit, unlinked fill of one vector network region with a solid colour.
    SetVectorRegionFill {
        #[serde(with = "guid_wire")]
        target: Guid,
        region: u32,
        hex: String,
    },
    /// Creates a local style: `paint` (fills and strokes) from `paints` or `from_node`'s fills,
    /// `effect` from `effects` or `from_node`, `text` and `grid` from `from_node`. Its id is
    /// reported in `created_ids`.
    CreateStyle {
        kind: StyleKind,
        name: String,
        #[serde(default, with = "guid_wire::opt")]
        from_node: Option<Guid>,
        #[serde(default)]
        paints: Option<Vec<PaintSpec>>,
        #[serde(default)]
        effects: Option<Vec<EffectSpec>>,
    },
    /// Renames and/or restyles a style; every layer using it is updated.
    UpdateStyle {
        #[serde(with = "guid_wire")]
        style: Guid,
        #[serde(default)]
        name: Option<String>,
        #[serde(default, with = "guid_wire::opt")]
        from_node: Option<Guid>,
        #[serde(default)]
        paints: Option<Vec<PaintSpec>>,
        #[serde(default)]
        effects: Option<Vec<EffectSpec>>,
    },
    /// Deletes a style; layers using it keep their look, detached.
    DeleteStyle {
        #[serde(with = "guid_wire")]
        style: Guid,
    },
    /// Creates a variable collection with modes (default one, `Mode 1`). `created_ids` lists
    /// the collection, then its modes.
    CreateVariableCollection {
        name: String,
        #[serde(default)]
        modes: Vec<String>,
    },
    /// Adds a mode (values copied from the first mode); its id is in `created_ids`.
    AddVariableMode {
        #[serde(with = "guid_wire")]
        collection: Guid,
        name: String,
    },
    RenameVariableMode {
        #[serde(with = "guid_wire")]
        collection: Guid,
        #[serde(with = "guid_wire")]
        mode: Guid,
        name: String,
    },
    /// Removes a mode (not the last one) and its values.
    RemoveVariableMode {
        #[serde(with = "guid_wire")]
        collection: Guid,
        #[serde(with = "guid_wire")]
        mode: Guid,
    },
    /// Creates a variable with `value` in every mode; its id is in `created_ids`.
    CreateVariable {
        #[serde(with = "guid_wire")]
        collection: Guid,
        name: String,
        kind: VarType,
        value: VarValue,
    },
    /// Sets a variable's value or alias for one mode, or replaces an alias with its resolved
    /// value. Layers bound to the variable are updated.
    SetVariableValue {
        #[serde(with = "guid_wire")]
        variable: Guid,
        #[serde(with = "guid_wire")]
        mode: Guid,
        value: VarValue,
    },
    RenameVariable {
        #[serde(with = "guid_wire")]
        variable: Guid,
        name: String,
    },
    /// Deletes a variable; layers, paints and aliases using it keep their current values.
    DeleteVariable {
        #[serde(with = "guid_wire")]
        variable: Guid,
    },
    /// Sets which fields a variable may drive (`all_scopes` alone means every field). Layers
    /// already bound to a field outside the new scopes keep their values.
    SetVariableScopes {
        #[serde(with = "guid_wire")]
        variable: Guid,
        scopes: Vec<VarScope>,
    },
    /// Sets a variable's code syntax for one platform (`value: null` removes that platform's).
    SetVariableCodeSyntax {
        #[serde(with = "guid_wire")]
        variable: Guid,
        platform: CodePlatform,
        #[serde(default)]
        value: Option<String>,
    },
    /// Binds a number, string or bool variable to a layer field (`variable: null` unbinds and
    /// keeps the value). Colour variables bind to paints with `bind_paint_variable`.
    BindVariable {
        #[serde(with = "guid_wire")]
        target: Guid,
        field: BindField,
        #[serde(default, with = "guid_wire::opt")]
        variable: Option<Guid>,
    },
    /// Makes a layer a mask for the layers above it in its parent (`null` stops masking).
    SetMask {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        mask: Option<MaskKind>,
    },
    /// Replaces a frame's layout grids (detaching a grid style).
    SetLayoutGrids {
        #[serde(with = "guid_wire")]
        target: Guid,
        grids: Vec<GridSpec>,
    },
    /// Replaces a layer's export settings.
    SetExportSettings {
        #[serde(with = "guid_wire")]
        target: Guid,
        settings: Vec<ExportSpec>,
    },
    /// Changes one export row, appends at the list length, or removes a row with null.
    EditExportSetting {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
        setting: Option<ExportSpec>,
    },
    /// Replaces a layer's prototype reactions.
    SetReactions {
        #[serde(with = "guid_wire")]
        target: Guid,
        reactions: Vec<ReactionSpec>,
    },
    /// Starts a prototype flow at a top-level frame (`name: null` removes the start).
    SetFlowStart {
        #[serde(with = "guid_wire")]
        frame: Guid,
        #[serde(default)]
        name: Option<String>,
    },
    /// Sets how a frame scrolls in a prototype (`overflow`: none, horizontal, vertical, both)
    /// and how a child moves when its parent scrolls (`behavior`: scrolls, fixed, sticky).
    SetScrollBehavior {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        overflow: Option<String>,
        #[serde(default)]
        behavior: Option<String>,
    },
    /// Sets overlay placement and outside-click behavior on a destination frame.
    SetOverlaySettings {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        position: Option<String>,
        #[serde(default)]
        close_on_click_outside: Option<bool>,
    },
    /// Adds an annotation (a text label, optionally in a category) to a layer.
    AddAnnotation {
        #[serde(with = "guid_wire")]
        target: Guid,
        label: String,
        #[serde(default, with = "guid_wire::opt")]
        category: Option<Guid>,
    },
    /// Edits annotation `index` of a layer: its text and/or category. Pinned properties and
    /// other fields of the annotation are kept.
    EditAnnotation {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
        #[serde(default)]
        label: Option<String>,
        #[serde(default, with = "guid_wire::opt")]
        category: Option<Guid>,
    },
    /// Removes annotation `index` of a layer.
    RemoveAnnotation {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
    },
    /// Adds a custom annotation category (`id` is generated when absent).
    AddAnnotationCategory {
        #[serde(default, with = "guid_wire::opt")]
        id: Option<Guid>,
        label: String,
        color: AnnotationColor,
    },
    /// Renames or recolours a custom annotation category. Preset categories cannot be edited.
    EditAnnotationCategory {
        #[serde(with = "guid_wire")]
        id: Guid,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        color: Option<AnnotationColor>,
    },
    /// Removes an annotation category that no annotation uses.
    RemoveAnnotationCategory {
        #[serde(with = "guid_wire")]
        id: Guid,
    },
    /// Adds a measurement line from layer `from` to layer `to` (on the same page), leaving
    /// `from` at `side`. The line follows the layers' geometry; nothing is stored about it.
    AddMeasurement {
        #[serde(with = "guid_wire")]
        from: Guid,
        #[serde(with = "guid_wire")]
        to: Guid,
        side: AnnotationSide,
        #[serde(default)]
        same_side: bool,
        #[serde(default)]
        free_text: Option<String>,
    },
    /// Removes measurement `index` stored on `target` (the layer the line leaves from).
    RemoveMeasurement {
        #[serde(with = "guid_wire")]
        target: Guid,
        index: usize,
    },
    /// Sets the keyframe of a `KEYFRAME_TRACK` at `time_us` (µs): updates its value (and `easing`
    /// when given), or inserts one there, which needs `easing`. `easing` is the cubic bezier
    /// handles `[p1x, p1y, p2x, p2y]`. The track's keyframes must be `FLOAT`. Use `MoveKeyframe`
    /// to move while keeping the node; delete and insert to replace it. The new keyframe's id
    /// is in `created_ids`.
    SetKeyframe {
        #[serde(with = "guid_wire")]
        track: Guid,
        time_us: i64,
        value: f64,
        #[serde(default)]
        easing: Option<[f64; 4]>,
    },
    /// Sets the point `(x, y)` of the existing keyframe of a `VECTOR` `KEYFRAME_TRACK` at
    /// `time_us` (µs), keeping its id, easing and other fields. Refuses a time with no keyframe.
    SetKeyframeVector {
        #[serde(with = "guid_wire")]
        track: Guid,
        time_us: i64,
        x: f64,
        y: f64,
    },
    /// Inserts a keyframe holding the point `(x, y)` into a `VECTOR` `KEYFRAME_TRACK` at `time_us`
    /// (µs). It copies the nearest keyframe's fields (easing and the like) and takes a new id,
    /// which is in `created_ids`. Refuses a time that already has a keyframe.
    InsertKeyframeVector {
        #[serde(with = "guid_wire")]
        track: Guid,
        time_us: i64,
        x: f64,
        y: f64,
    },
    /// Adds a motion track that drives `property` (one of `keyframes::MOTION_TRACK_PROPERTIES`,
    /// such as `OPACITY` or `MOTION_SCALE_X`) of `layer`, with one keyframe at 0 µs holding the
    /// layer's current value. Refuses a property the layer already binds. `created_ids` gets the
    /// new track's id, then its keyframe's.
    CreateMotionTrack {
        #[serde(with = "guid_wire")]
        layer: Guid,
        property: String,
    },
    /// Removes the keyframe of a `KEYFRAME_TRACK` at `time_us`; a track keeps at least one.
    DeleteKeyframe {
        #[serde(with = "guid_wire")]
        track: Guid,
        time_us: i64,
    },
    /// Moves an existing FLOAT or VECTOR keyframe without replacing its node, value, easing, or
    /// other fields. Refuses mixed or unbound tracks and time collisions.
    MoveKeyframe {
        #[serde(with = "guid_wire")]
        track: Guid,
        time_us: i64,
        new_time_us: i64,
    },
    /// Raw escape hatch: sets or unsets arbitrary Kiwi-validated `NodeChange` fields directly.
    PatchRaw {
        #[serde(with = "guid_wire")]
        target: Guid,
        #[serde(default)]
        set: serde_json::Map<String, serde_json::Value>,
        #[serde(default)]
        unset: Vec<String>,
    },
}

/// Drop/inner shadow parameters for [`EditOp::SetEffects`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShadowSpec {
    #[serde(default)]
    pub inner: bool,
    pub rgba: [f64; 4],
    pub offset: [f64; 2],
    pub radius: f64,
    #[serde(default)]
    pub spread: f64,
}

/// Summary returned after running (or dry-running) a batch of [`EditOp`]s.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EditBatchReport {
    pub applied: bool,
    pub revision: u64,
    #[serde(default, with = "guid_wire::vec")]
    pub created_ids: Vec<Guid>,
    #[serde(default, with = "guid_wire::vec")]
    pub touched_nodes: Vec<Guid>,
    #[serde(default, with = "guid_wire::vec")]
    pub dirty_pages: Vec<Guid>,
    pub auto_layout_adjustments: usize,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

/// `BooleanCombine`'s fields in declaration order.
type BooleanCombineFields = (BooleanOp, Vec<Guid>, Option<String>, bool);

/// `boolean_combine` fields: `targets`, or the legacy pair `a`, `b` (exactly one form).
fn boolean_combine_wire<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BooleanCombineFields, D::Error> {
    #[derive(Deserialize)]
    struct Wire {
        operation: BooleanOp,
        #[serde(default, with = "guid_wire::opt_vec")]
        targets: Option<Vec<Guid>>,
        #[serde(default, with = "guid_wire::opt")]
        a: Option<Guid>,
        #[serde(default, with = "guid_wire::opt")]
        b: Option<Guid>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        ordered: bool,
    }
    let w = Wire::deserialize(d)?;
    let (targets, ordered) = match (w.targets, w.a, w.b) {
        (Some(t), None, None) => (t, w.ordered),
        (None, Some(a), Some(b)) => (vec![a, b], true),
        _ => {
            return Err(serde::de::Error::custom(
                "boolean_combine needs either `targets` or both `a` and `b`",
            ));
        }
    };
    Ok((w.operation, targets, w.name, ordered))
}

fn default_font_family() -> String {
    "Inter".into()
}
fn default_font_style() -> String {
    "Regular".into()
}
fn default_font_size() -> f64 {
    16.0
}
fn default_black_hex() -> String {
    "#111111".into()
}
fn default_dup_dx() -> f64 {
    24.0
}
fn default_dup_dy() -> f64 {
    24.0
}
fn default_scale_fill() -> String {
    "FILL".into()
}
fn default_one() -> f64 {
    1.0
}
fn default_fill_paints() -> String {
    "fillPaints".into()
}
