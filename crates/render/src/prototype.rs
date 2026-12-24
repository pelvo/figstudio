//! Prototype flows and links read from a document, and a player that follows them. Shared by
//! the app's Preview, the CLI `prototype` command and the MCP `get_prototype` tool.
//!
//! Played: links that navigate to a frame, go back, change a variant, open, swap or close an
//! overlay, set a variable, or take a branch of a conditional.
//! Every other interaction (hover overlays, scroll to, URLs) is listed with [`Link::step`]
//! `None`, so each surface can count it instead of hiding it.
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;

use figstudio_fig::edit::{Comparison, MAX_CONDITION_DEPTH};
use figstudio_fig::resolve::{self, InstancePath};
use figstudio_fig::tokens::{Tokens, Value};
use figstudio_fig::{Document, Guid, Node, Val};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{Affine, Point, Rect, Vec2};
use vello_cpu::{RenderContext, RenderSettings};

use crate::geom::size;
use crate::{
    Ctx, Inspect, MAX_RENDER_WORK, Renderer, absolute_transform, node_bounds, paint,
    transformed_bounds,
};

/// Most links listed for one screen; beyond it [`Screen::truncated`] is set.
pub const MAX_LINKS: usize = 5_000;

/// A flow starting point: a named entry into the prototype.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    pub name: String,
    pub description: String,
    pub page: Guid,
    /// The frame the flow starts on.
    pub start: Guid,
}

/// The flows of the visible pages, in page order and then in Figma's flow order.
pub fn flows(doc: &Document) -> Vec<Flow> {
    let mut found: Vec<(usize, &str, Flow)> = doc
        .nodes
        .iter()
        .filter_map(|node| {
            let start = node.data.get("prototypeStartingPoint")?;
            let page = doc.page_of(node.id)?;
            let index = doc.pages.iter().position(|p| *p == page)?;
            Some((
                index,
                start.text("position").unwrap_or(""),
                Flow {
                    name: start.text("name").unwrap_or("").to_owned(),
                    description: start.text("description").unwrap_or("").to_owned(),
                    page,
                    start: node.id,
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    found.into_iter().map(|(_, _, flow)| flow).collect()
}

/// The frames Present steps through on `page`, as Figma does: visible frames that are not
/// component sets or groups, at the top level or inside sections. Figma sorts each level
/// (a section is one item with its own box) by "left first when they overlap vertically,
/// else top first", with a stable insertion sort from layer order. That comparison is not
/// transitive, so the sort itself is part of the order; matched against Figma on real files.
pub fn frames(doc: &Document, page: Guid) -> Vec<Guid> {
    let mut found = Vec::new();
    in_order(doc, page, &mut found, 0);
    found
}

/// Appends the frames under `parent` in Figma's Present order (see [`frames`]).
fn in_order(doc: &Document, parent: Guid, found: &mut Vec<Guid>, depth: usize) {
    if depth > 64 {
        return;
    }
    let mut items: Vec<(Rect, Guid, bool)> = doc
        .children(parent)
        .iter()
        .filter_map(|id| {
            let node = doc.node(*id)?;
            if node.data.flag("visible") == Some(false) {
                return None;
            }
            let section = match node.kind.as_str() {
                "SECTION" => true,
                // A group is stored as a frame that resizes to fit; component sets are frames too.
                "FRAME"
                    if node.data.flag("isStateGroup") != Some(true)
                        && node.data.flag("resizeToFit") != Some(true) =>
                {
                    false
                }
                _ => return None,
            };
            Some((node_bounds(doc, *id)?, *id, section))
        })
        .collect();
    let before = |a: &Rect, b: &Rect| {
        // Boxes that only touch count as overlapping too.
        let (major, minor) = if a.y0 <= b.y1 && b.y0 <= a.y1 {
            (a.x0.total_cmp(&b.x0), a.y0.total_cmp(&b.y0))
        } else {
            (a.y0.total_cmp(&b.y0), a.x0.total_cmp(&b.x0))
        };
        major.then(minor).is_lt()
    };
    for i in 1..items.len() {
        let mut j = i;
        while j > 0 && before(&items[j].0, &items[j - 1].0) {
            items.swap(j, j - 1);
            j -= 1;
        }
    }
    for (_, id, section) in items {
        if section {
            in_order(doc, id, found, depth + 1);
        } else {
            found.push(id);
        }
    }
}

/// Whether `id` and every ancestor up to its page are visible.
fn shown(doc: &Document, id: Guid) -> bool {
    let mut seen = HashSet::new();
    let mut cur = doc.node(id);
    while let Some(node) = cur {
        if !seen.insert(node.id) || node.data.flag("visible") == Some(false) {
            return false;
        }
        if node.kind == "CANVAS" {
            return true;
        }
        cur = node.parent.and_then(|p| doc.node(p));
    }
    false
}

/// Where Preview starts on `page`, as in Figma: the screen holding `selection`, else the
/// page's first flow, else the page's first frame in [`frames`] order.
pub fn start(doc: &Document, page: Guid, selection: Option<Guid>) -> Option<Guid> {
    let flows = flows(doc);
    selection
        .and_then(|id| screen_of(doc, id))
        .or_else(|| {
            flows
                .iter()
                .find(|f| f.page == page && shown(doc, f.start))
                .map(|f| f.start)
        })
        .or_else(|| frames(doc, page).first().copied())
}

/// The top-level frame (a child of the page or of a section) that holds `id`.
pub fn screen_of(doc: &Document, id: Guid) -> Option<Guid> {
    let mut seen = HashSet::new();
    let mut cur = doc.node(id)?;
    loop {
        if !seen.insert(cur.id) {
            return None;
        }
        let parent = doc.node(cur.parent?)?;
        if matches!(parent.kind.as_str(), "CANVAS" | "SECTION") {
            return matches!(cur.kind.as_str(), "FRAME" | "INSTANCE" | "SYMBOL").then_some(cur.id);
        }
        cur = parent;
    }
}

/// The colour behind a screen: the page's prototype background, else black, as in Figma.
pub fn background(doc: &Document, page: Guid) -> AlphaColor<Srgb> {
    doc.node(page)
        .and_then(|p| paint::color(p.data.get("prototypeBackgroundColor"), 1.0))
        // Figma's Present shows black where the page sets no prototype background.
        .unwrap_or(AlphaColor::new([0.0, 0.0, 0.0, 1.0]))
}

/// A layer: a document node or a node inside an instance.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
    Node(Guid),
    Path(InstancePath),
}

impl Layer {
    /// The layer as a guid path: the document node, or the instance and its override keys.
    pub fn key(&self) -> Vec<Guid> {
        match self {
            Layer::Node(id) => vec![*id],
            Layer::Path(path) => std::iter::once(path.instance())
                .chain(path.keys().iter().copied())
                .collect(),
        }
    }
}

/// What a running prototype has changed that the drawing must show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Instances showing another variant, by [`Layer::key`]: the component they show instead.
    pub swaps: HashMap<Vec<Guid>, Guid>,
    /// Scrolled frames, by [`Layer::key`]: how far their content is scrolled, in whole
    /// units of the frame (whole units keep states comparable and their tiles reusable).
    pub scrolls: HashMap<Vec<Guid>, (i32, i32)>,
    /// Variable modes switched by played "Set variable mode" actions, by collection: each wins
    /// over the mode the frames set, for the rest of the session.
    pub modes: HashMap<Guid, Guid>,
    /// Which part of the picture to draw (the app draws scrolling frames as layers).
    pub pass: Pass,
}

/// What a render draws of a screen: all of it, or one part of a scroll-layered picture. The
/// app draws the base, then each scrolling frame's content shifted by its scroll offset and
/// clipped to the frame, then its pinned children: scrolling moves layers, it never re-renders.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Pass {
    /// Everything, scroll offsets applied.
    #[default]
    Full,
    /// Everything but the content of these scrolling frames (by layer key), drawn empty.
    Base(Vec<Vec<Guid>>),
    /// Only this frame's scrolling content (not its fixed or sticky children), unclipped and
    /// unscrolled.
    Content(Vec<Guid>),
    /// Only this child (a document node id) of this frame, unscrolled.
    Pinned(Vec<Guid>, Guid),
}

impl Pass {
    /// Whether the walk draws nothing until it reaches a frame.
    pub(crate) fn starts_hidden(&self) -> bool {
        matches!(self, Pass::Content(_) | Pass::Pinned(..))
    }
}

/// Which children of a scroll layer's frame a pass draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChildFilter {
    Scrolling,
    Only(Guid),
}

impl ChildFilter {
    pub(crate) fn keeps(&self, child: Guid, data: &Val) -> bool {
        match self {
            ChildFilter::Scrolling => pin_of(data).is_none(),
            ChildFilter::Only(id) => *id == child,
        }
    }
}

/// A child of a scrolling frame that does not scroll with its content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pin {
    /// Stays where it is.
    Fixed,
    /// Scrolls until its top left (in the frame's units) reaches the frame's edge.
    Sticky(f64, f64),
}

impl Pin {
    /// How far (page units of the frame) the child moves at scroll `offset`.
    pub fn shift(self, (dx, dy): (f64, f64)) -> (f64, f64) {
        match self {
            Pin::Fixed => (0.0, 0.0),
            Pin::Sticky(x, y) => (-dx.min(x.max(0.0)), -dy.min(y.max(0.0))),
        }
    }
}

/// The pin of a scrolling frame's child, from Figma's `scrollBehavior`.
fn pin_of(child: &Val) -> Option<Pin> {
    let at = |m: &str| {
        child
            .path(&["transform", m])
            .and_then(Val::as_f32)
            .map_or(0.0, f64::from)
    };
    match child.text("scrollBehavior") {
        Some("FIXED_WHEN_CHILD_OF_SCROLLING_FRAME") => Some(Pin::Fixed),
        Some("STICKY_SCROLLS") => Some(Pin::Sticky(at("m02"), at("m12"))),
        _ => None,
    }
}

/// A frame that scrolls its content in Preview: Figma's overflow scrolling on a frame that
/// clips its content.
#[derive(Clone, Debug, PartialEq)]
pub struct Scroller {
    pub layer: Layer,
    /// The frame's box: the viewport the content scrolls in.
    pub area: Area,
    /// The clipping frames around it.
    pub clips: Vec<Area>,
    /// How far the content reaches, in the frame's units from its top left.
    pub content: (f64, f64),
    /// Scrolls across, down.
    pub axes: (bool, bool),
    /// Its children that do not scroll with the content, by document node id, back to front.
    pub pinned: Vec<(Guid, Pin)>,
    /// Inside another scrolling frame's content (drawn as part of that frame's layer).
    pub nested: bool,
}

impl Scroller {
    /// The largest offset the content allows on each axis.
    pub fn max(&self) -> (i32, i32) {
        let reach = |on: bool, content: f64, view: f64| {
            if on {
                (content - view).max(0.0).floor() as i32
            } else {
                0
            }
        };
        (
            reach(self.axes.0, self.content.0, self.area.width),
            reach(self.axes.1, self.content.1, self.area.height),
        )
    }
}

/// The transform scrolling adds to a child of a frame scrolled by `offset`: by the offset,
/// none for a child fixed in place, and for a sticky child only until it reaches the frame's
/// top or left edge, where it stays (Figma's scroll behaviours).
pub(crate) fn scrolled(child: &Val, offset: (f64, f64)) -> Affine {
    match pin_of(child) {
        Some(pin) => Affine::translate(pin.shift(offset)),
        None => Affine::translate((-offset.0, -offset.1)),
    }
}

/// Which axes a frame scrolls, from Figma's `scrollDirection`; `None` if it does not, or
/// does not clip its content (Figma scrolls only clipped frames).
fn scroll_axes(kind: &str, data: &Val) -> Option<(bool, bool)> {
    if !crate::geom::clips_content(kind, data) {
        return None;
    }
    match data.text("scrollDirection")? {
        "HORIZONTAL" => Some((true, false)),
        "VERTICAL" => Some((false, true)),
        "BOTH" => Some((true, true)),
        _ => None,
    }
}

/// Fields of an instance that are not its look: never taken from a swapped-in variant.
const KEEP_ON_SWAP: &[&str] = &[
    "guid",
    "parentIndex",
    "name",
    "type",
    "transform",
    "symbolData",
    "overriddenSymbolID",
    "overrideKey",
    "componentPropAssignments",
    "componentPropDefs",
    "isStateGroup",
    "isPublishable",
    "variantPropSpecs",
    "phase",
    "editInfo",
    "key",
    "version",
    "userFacingVersion",
    "publishedVersion",
    "sharedSymbolReference",
    "visible",
    "locked",
];

impl Ctx<'_> {
    /// The layer key of `node` drawn at override `path`: the node, or the outer instance and
    /// the path's keys.
    fn layer_key(&self, node: Guid, path: Option<&[Guid]>) -> Option<Vec<Guid>> {
        match path {
            None => Some(vec![node]),
            Some(keys) => Some(
                std::iter::once(self.outer?)
                    .chain(keys.iter().copied())
                    .collect(),
            ),
        }
    }

    /// The children filter of the scroll layer pass at frame `node`, if this is its frame.
    pub(crate) fn layer_target(&self, node: Guid, path: Option<&[Guid]>) -> Option<ChildFilter> {
        let key = self.layer_key(node, path)?;
        match &self.prototype.pass {
            Pass::Content(frame) if *frame == key => Some(ChildFilter::Scrolling),
            Pass::Pinned(frame, child) if *frame == key => Some(ChildFilter::Only(*child)),
            _ => None,
        }
    }

    /// Whether the base pass draws frame `node` empty (its content is a layer).
    pub(crate) fn layered_out(&self, node: Guid, path: Option<&[Guid]>) -> bool {
        match &self.prototype.pass {
            Pass::Base(frames) => self
                .layer_key(node, path)
                .is_some_and(|k| frames.contains(&k)),
            _ => false,
        }
    }

    /// How far the prototype state scrolls the content of frame `node`, if at all.
    pub(crate) fn scroll_of(
        &self,
        node: Guid,
        path: Option<&[Guid]>,
        data: &Val,
    ) -> Option<(f64, f64)> {
        // Layer passes draw their frame's content unscrolled; the app shifts it.
        if self.prototype.scrolls.is_empty() || self.prototype.pass.starts_hidden() {
            return None;
        }
        let kind = data.text("type").unwrap_or("");
        scroll_axes(kind, data)?;
        let (x, y) = *self.prototype.scrolls.get(&self.layer_key(node, path)?)?;
        Some((f64::from(x), f64::from(y)))
    }

    /// Records `node` when it scrolls its content (Links walks); returns whether it does.
    pub(crate) fn found_scroller(
        &mut self,
        node: &Node,
        path: Option<&[Guid]>,
        world: Affine,
        data: &Val,
    ) -> bool {
        let Some(axes) = scroll_axes(&node.kind, data) else {
            return false;
        };
        let Some(key) = self.layer_key(node.id, path) else {
            return false;
        };
        let layer = match path {
            None => Layer::Node(node.id),
            Some(_) => match InstancePath::new(key) {
                Some(p) => Layer::Path(p),
                None => return false,
            },
        };
        // The content's reach, from the children as stored (in the frame's units); for an
        // instance, its component's children.
        let parent = if node.kind == "INSTANCE" {
            resolve::symbol_id(data).unwrap_or(node.id)
        } else {
            node.id
        };
        let mut content = (0.0f64, 0.0f64);
        let mut pinned = Vec::new();
        for child in self
            .doc
            .children(parent)
            .iter()
            .filter_map(|c| self.doc.node(*c))
        {
            if child.data.flag("visible") == Some(false) {
                continue;
            }
            if let Some(pin) = pin_of(&child.data) {
                pinned.push((child.id, pin));
            }
            let (w, h) = size(&child.data);
            let b = transformed_bounds(
                crate::geom::affine(child.data.get("transform")),
                Rect::new(0.0, 0.0, w, h),
            );
            content = (content.0.max(b.x1), content.1.max(b.y1));
        }
        let (width, height) = size(data);
        self.scrollers.push(Scroller {
            layer,
            area: Area {
                transform: world,
                width,
                height,
            },
            clips: self.clips.clone(),
            content,
            axes,
            pinned,
            nested: self.scroll_depth > 0,
        });
        true
    }

    /// `data` of instance `node` showing the variant the prototype swapped it to, if any. As
    /// in Figma, the new variant's own look (fills, size, layout…) replaces the old variant's
    /// wherever the instance did not override it; overrides stay.
    pub(crate) fn swapped_variant(
        &self,
        node: &Node,
        path: Option<&[Guid]>,
        data: &Val,
    ) -> Option<(Val, HashMap<Guid, Guid>)> {
        if node.kind != "INSTANCE" || self.prototype.swaps.is_empty() {
            return None;
        }
        let key: Vec<Guid> = match path {
            None => vec![node.id],
            Some(keys) => std::iter::once(self.outer?)
                .chain(keys.iter().copied())
                .collect(),
        };
        let to = *self.prototype.swaps.get(&key)?;
        let new = self.doc.node(to)?;
        let old = resolve::symbol_id(data).and_then(|id| self.doc.node(id));
        let mut out = data.clone();
        if let (Some(old), Val::Obj(new_fields), Val::Obj(fields)) = (old, &new.data, &mut out) {
            let inherited = |k: &str| data.get(k) == old.data.get(k);
            for (k, v) in new_fields.iter() {
                if !KEEP_ON_SWAP.contains(&k) && inherited(k) {
                    fields.insert(k, v.clone());
                }
            }
            let gone: Vec<&'static str> = fields
                .keys()
                .filter(|k| !KEEP_ON_SWAP.contains(k) && new.data.get(k).is_none() && inherited(k))
                .collect();
            for k in gone {
                fields.remove(k);
            }
        }
        out.set("overriddenSymbolID", to.to_val());
        let mut remap = HashMap::new();
        if let Some(old) = old {
            match_layers(self.doc, new.id, old.id, &mut remap, 0);
        }
        Some((out, remap))
    }
}

/// Maps the layer keys under variant `new` to those of the matching layers under `old`, as
/// Figma keeps overrides across a variant swap: by name and type, in order. Nested instances
/// are matched but not entered (their layers belong to their own component).
fn match_layers(doc: &Document, new: Guid, old: Guid, map: &mut HashMap<Guid, Guid>, depth: usize) {
    if depth > 32 {
        return;
    }
    let mut free: Vec<&Node> = doc
        .children(old)
        .iter()
        .filter_map(|id| doc.node(*id))
        .collect();
    for child in doc.children(new).iter().filter_map(|id| doc.node(*id)) {
        let Some(at) = free
            .iter()
            .position(|o| o.name == child.name && o.kind == child.kind)
        else {
            continue;
        };
        let other = free.remove(at);
        map.insert(child.override_key(), other.override_key());
        if child.kind != "INSTANCE" {
            match_layers(doc, child.id, other.id, map, depth + 1);
        }
    }
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Layer::Node(id) => id.fmt(f),
            Layer::Path(path) => path.fmt(f),
        }
    }
}

/// What a played link does.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Navigate(Guid),
    Back,
    /// Show variant `to` in place of instance `target` (Figma's "change to").
    Swap {
        target: Layer,
        to: Guid,
    },
    /// Open frame `to` over the screen, placed as its overlay settings say. `at` is the page
    /// point its top left goes to for a manual position: the trigger layer's top left plus
    /// the link's stored offset.
    Overlay {
        to: Guid,
        at: Option<Point>,
    },
    /// Figma's "Swap overlay": replace the newest overlay with `to` (placed as for
    /// [`Step::Overlay`]); with none open, go to the frame as a screen (checked by playing a
    /// file in Figma).
    SwapOverlay {
        to: Guid,
        at: Option<Point>,
    },
    /// Close the newest overlay.
    Close,
    /// Figma's "Set variable": the variable takes `value` for the rest of the session.
    SetVariable {
        variable: Guid,
        value: Value,
    },
    /// Figma's "Set variable mode": the collection takes `mode` for the rest of the session (see
    /// [`State::modes`]).
    SetVariableMode {
        collection: Guid,
        mode: Guid,
    },
    /// Figma's conditional actions: `then` when `condition` holds, else `otherwise`.
    Branch {
        condition: Test,
        then: Vec<Step>,
        otherwise: Vec<Step>,
    },
}

/// A conditional's test as playback evaluates it: a comparison of a variable with a value, or
/// `and`, `or` and `not` of tests.
#[derive(Clone, Debug, PartialEq)]
pub enum Test {
    Compare {
        variable: Guid,
        comparison: Comparison,
        operand: Value,
        /// The variable's value in the document, which holds until the session sets it.
        default: Option<Value>,
    },
    And(Vec<Test>),
    Or(Vec<Test>),
    Not(Box<Test>),
}

impl Test {
    /// Whether the test holds, given the variables the session has set. `and` and `or` stop at
    /// the first child that decides them.
    fn holds(&self, set: &HashMap<Guid, Value>) -> bool {
        match self {
            Self::Compare {
                variable,
                comparison,
                operand,
                default,
            } => comparison_holds(*comparison, set.get(variable).or(default.as_ref()), operand),
            Self::And(tests) => tests.iter().all(|t| t.holds(set)),
            Self::Or(tests) => tests.iter().any(|t| t.holds(set)),
            Self::Not(test) => !test.holds(set),
        }
    }
}

/// A layer's box placed on the page: `transform` maps `0..w × 0..h` to page space, so a
/// rotated or skewed layer keeps its shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub transform: Affine,
    pub width: f64,
    pub height: f64,
}

impl Area {
    pub fn contains(&self, p: Point) -> bool {
        if self.transform.determinant().abs() < 1e-12 {
            return false;
        }
        let local = self.transform.inverse() * p;
        (0.0..=self.width).contains(&local.x) && (0.0..=self.height).contains(&local.y)
    }

    /// The four corners in page space, clockwise from the layer's top left.
    pub fn corners(&self) -> [Point; 4] {
        let (w, h) = (self.width, self.height);
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| self.transform * Point::new(x, y))
    }

    fn bounds(&self) -> Rect {
        transformed_bounds(self.transform, Rect::new(0.0, 0.0, self.width, self.height))
    }
}

/// One action of one interaction on a layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub layer: Layer,
    pub name: String,
    /// The layer's page-space bounding box.
    pub bounds: Rect,
    /// The layer's shape, for hit tests and outlines.
    pub area: Area,
    /// The clipping frames around the layer: a point outside any of them does not hit it.
    pub clips: Vec<Area>,
    /// Figma's interaction type, such as `ON_CLICK`, `ON_HOVER` or `AFTER_TIMEOUT`.
    pub trigger: &'static str,
    /// For a link to a layer, Figma's navigation type (`NAVIGATE`, `OVERLAY`, `SWAP_STATE`,
    /// `SCROLL_TO`, …); otherwise its connection type (`BACK`, `CLOSE`, `URL`, …).
    pub action: &'static str,
    /// The layer the link goes to, as stored (it may be missing from this file).
    pub destination: Option<Guid>,
    pub url: Option<String>,
    /// Figma's transition type, such as `INSTANT_TRANSITION` or `SMART_ANIMATE`.
    pub transition: &'static str,
    /// Seconds the transition takes (Figma's default, 0.3, when none is stored).
    pub duration: f64,
    /// Figma's easing type of the transition, such as `OUT_CUBIC` (default `OUT_CUBIC`).
    pub easing: &'static str,
    /// The stored cubic-bezier control points of a `CUSTOM_CUBIC` easing (`x1, y1, x2, y2`).
    pub easing_points: Option<[f64; 4]>,
    /// What the player does on it; `None` when the link is not played.
    pub step: Option<Step>,
    /// Seconds before an `AFTER_TIMEOUT` link fires.
    pub delay: f64,
}

/// One frame of the prototype and its links in paint order (back to front).
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub frame: Guid,
    pub links: Vec<Link>,
    /// More links or instance nodes than the limits; the list is incomplete.
    pub truncated: bool,
    /// The frames that scroll their content, back to front.
    pub scrollers: Vec<Scroller>,
    /// The frame's page-space bounding box.
    pub bounds: Rect,
    /// Whether, as an overlay, a click outside the frame closes it.
    pub close_outside: bool,
}

impl Screen {
    /// The screen with everything moved by `by` (an overlay where it is placed).
    pub fn moved(&self, by: Vec2) -> Screen {
        let to = Affine::translate(by);
        let area = |a: &Area| Area {
            transform: to * a.transform,
            ..*a
        };
        Screen {
            frame: self.frame,
            links: self
                .links
                .iter()
                .map(|l| Link {
                    bounds: l.bounds + by,
                    area: area(&l.area),
                    clips: l.clips.iter().map(area).collect(),
                    ..l.clone()
                })
                .collect(),
            truncated: self.truncated,
            scrollers: self
                .scrollers
                .iter()
                .map(|s| Scroller {
                    area: area(&s.area),
                    clips: s.clips.iter().map(area).collect(),
                    ..s.clone()
                })
                .collect(),
            bounds: self.bounds + by,
            close_outside: self.close_outside,
        }
    }

    /// The links of `frame`, inside instances too, found in one walk the way the renderer
    /// draws it (overrides applied, hidden layers left out).
    pub fn read(renderer: &mut Renderer, doc: &Document, frame: Guid) -> Screen {
        let mut canvas = RenderContext::new_with(1, 1, RenderSettings::default());
        let mut ctx = renderer.context(doc, &mut canvas, Rect::ZERO, MAX_RENDER_WORK, 0);
        ctx.inspect = Some(Inspect::Links);
        if let Some(node) = doc.node(frame) {
            let parent = node
                .parent
                .map_or(Affine::IDENTITY, |p| absolute_transform(doc, p));
            if ctx.charge_work() {
                ctx.draw(node, parent, None);
            }
        }
        let mut screen = Screen {
            frame,
            links: Vec::new(),
            truncated: ctx.exhausted
                || ctx.stats.depth_skipped > 0
                || ctx.stats.invalid_transforms > 0,
            scrollers: std::mem::take(&mut ctx.scrollers),
            bounds: node_bounds(doc, frame).unwrap_or(Rect::ZERO),
            close_outside: doc
                .node(frame)
                .and_then(|n| n.data.text("overlayBackgroundInteraction"))
                == Some("CLOSE_ON_CLICK_OUTSIDE"),
        };
        let mut variants: HashMap<Vec<Guid>, Option<Guid>> = std::mem::take(&mut ctx.variants)
            .into_iter()
            .map(|(k, v)| (k, Some(v)))
            .collect();
        for found in std::mem::take(&mut ctx.found) {
            screen.push(doc, &ctx.prototype, &ctx.definitions, &mut variants, found);
            if screen.truncated {
                break;
            }
        }
        screen
    }

    fn push(
        &mut self,
        doc: &Document,
        state: &State,
        definitions: &Arc<resolve::Definitions>,
        variants: &mut HashMap<Vec<Guid>, Option<Guid>>,
        found: Found,
    ) {
        let Found {
            layer,
            area,
            clips,
            data,
        } = found;
        let data = &data;
        let bounds = area.bounds();
        let name = data.text("name").unwrap_or("");
        let mut scope = Scope {
            doc,
            state,
            definitions,
            variants,
        };
        for interaction in interactions(doc, data) {
            if interaction.flag("isDeleted") == Some(true) {
                continue;
            }
            let trigger =
                name_of(interaction.path(&["event", "interactionType"])).unwrap_or("NONE");
            for action in interaction.get("actions").map_or(&[][..], Val::items) {
                let destination = action.get("transitionNodeID").and_then(Val::as_guid);
                let kind = kind_of(action, destination);
                if trigger == "NONE" || kind == "NONE" {
                    continue;
                }
                if self.links.len() >= MAX_LINKS {
                    self.truncated = true;
                    return;
                }
                let step = if !TRIGGERS.contains(&trigger) {
                    None
                } else {
                    step_of(
                        &mut scope,
                        &layer,
                        bounds,
                        trigger,
                        action,
                        kind,
                        destination,
                    )
                };
                self.links.push(Link {
                    layer: layer.clone(),
                    name: name.to_owned(),
                    bounds,
                    area,
                    clips: clips.clone(),
                    trigger,
                    action: kind,
                    destination,
                    url: action.text("connectionURL").map(str::to_owned),
                    transition: name_of(action.get("transitionType"))
                        .unwrap_or("INSTANT_TRANSITION"),
                    duration: action
                        .get("transitionDuration")
                        .and_then(Val::as_f32)
                        // Figma stores whole milliseconds; undo the f32 rounding.
                        .map_or(DEFAULT_DURATION, |d| {
                            (f64::from(d) * 1000.0).round().max(0.0) / 1000.0
                        }),
                    easing: name_of(action.get("easingType")).unwrap_or("OUT_CUBIC"),
                    easing_points: custom_points(action),
                    step,
                    delay: interaction
                        .path(&["event", "transitionTimeout"])
                        .and_then(Val::as_f32)
                        .map_or(0.8, f64::from),
                });
            }
        }
    }

    /// What a click at page point `p` does: on the front-most layer with an "On click" link
    /// there, its first played action, else its first action (not played).
    pub fn hit(&self, p: Point) -> Option<&Link> {
        let clicks = |l: &&Link| l.trigger == "ON_CLICK";
        let front = self
            .links
            .iter()
            .rev()
            .filter(clicks)
            .find(|l| l.area.contains(p) && l.clips.iter().all(|c| c.contains(p)))?;
        let mut on_layer = self
            .links
            .iter()
            .filter(clicks)
            .filter(|l| l.layer == front.layer);
        on_layer
            .clone()
            .find(|l| l.step.is_some())
            .or_else(|| on_layer.next())
    }

    /// Links the player does not play.
    pub fn skipped(&self) -> usize {
        self.links.iter().filter(|l| l.step.is_none()).count()
    }
}

/// The screens reachable from `starts` by played links, breadth first, at most `max`.
/// Returns them and whether `max` cut the list short.
pub fn reachable(
    renderer: &mut Renderer,
    doc: &Document,
    starts: &[Guid],
    max: usize,
) -> (Vec<Screen>, bool) {
    let mut seen: HashSet<Guid> = HashSet::new();
    let mut queue: VecDeque<Guid> = starts.iter().copied().filter(|s| seen.insert(*s)).collect();
    let mut screens = Vec::new();
    while let Some(frame) = queue.pop_front() {
        if screens.len() >= max {
            return (screens, true);
        }
        let screen = Screen::read(renderer, doc, frame);
        for link in &screen.links {
            if let Some(Step::Navigate(to)) = link.step
                && seen.insert(to)
            {
                queue.push_back(to);
            }
        }
        screens.push(screen);
    }
    (screens, false)
}

/// A frame a scroll goes to: the frame, its offset now and its largest offset.
type ScrollTarget<'s> = (&'s Scroller, (i32, i32), (i32, i32));

/// A pointer event in page space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Move(Point),
    Down(Point),
    Up(Point),
    /// The pointer left the screen.
    Leave,
    /// A scroll by `delta` page units (positive: towards the content's end) over a point.
    Scroll(Point, Vec2),
}

/// How far overlay frame `overlay` moves from its own place to where it opens over `base`,
/// by the stored position of `style`, the overlay whose placement applies (the frame itself,
/// or the overlay a swap replaced; centred when none is stored). `at` is the point a manual
/// position puts its top left on ([`Step::Overlay`]). `None` when either has no bounds.
pub fn overlay_offset(
    doc: &Document,
    base: Guid,
    overlay: Guid,
    style: Guid,
    at: Option<Point>,
) -> Option<Vec2> {
    let (b, o) = (node_bounds(doc, base)?, node_bounds(doc, overlay)?);
    let (w, h) = (o.width(), o.height());
    let position = doc
        .node(style)
        .and_then(|n| n.data.text("overlayPositionType"));
    let centre = (b.center().x - w / 2.0, b.center().y - h / 2.0);
    let (x, y) = match position.unwrap_or("CENTER") {
        "TOP_LEFT" => (b.x0, b.y0),
        "TOP_CENTER" => (centre.0, b.y0),
        "TOP_RIGHT" => (b.x1 - w, b.y0),
        "BOTTOM_LEFT" => (b.x0, b.y1 - h),
        "BOTTOM_CENTER" => (centre.0, b.y1 - h),
        "BOTTOM_RIGHT" => (b.x1 - w, b.y1 - h),
        // Figma anchors a manual position to the trigger layer (checked by playing a file in
        // Figma: top left = the trigger's top left + the link's `overlayRelativePosition`).
        "MANUAL" => at.map_or(centre, |p| (p.x, p.y)),
        _ => centre,
    };
    Some(Vec2::new(x - o.x0, y - o.y0))
}

/// The colour (`r, g, b, a`, straight alpha) an overlay frame dims the screen under it with,
/// from its "Background" setting; `None` when it has none.
pub fn overlay_dim(doc: &Document, overlay: Guid) -> Option<[f32; 4]> {
    let appearance = doc.node(overlay)?.data.get("overlayBackgroundAppearance")?;
    if appearance.text("backgroundType")? != "SOLID_COLOR" {
        return None;
    }
    let c = appearance.get("backgroundColor")?;
    Some([c.num("r")?, c.num("g")?, c.num("b")?, c.num("a")?])
}

/// Seconds a transition takes when the file stores none (Figma's default).
const DEFAULT_DURATION: f64 = 0.3;

/// The cubic-bezier control points (`x1, y1, x2, y2`) of a stored easing type, as the rest of
/// figstudio reads them; `None` for a straight line.
fn curve(easing: &str) -> Option<[f64; 4]> {
    Some(match easing {
        "LINEAR" => return None,
        "IN_CUBIC" | "EASE_IN" => [0.42, 0.0, 1.0, 1.0],
        "INOUT_CUBIC" | "EASE_IN_AND_OUT" => [0.42, 0.0, 0.58, 1.0],
        "IN_BACK_CUBIC" | "EASE_IN_BACK" => [0.3, -0.05, 0.7, -0.5],
        "OUT_BACK_CUBIC" | "EASE_OUT_BACK" => [0.45, 1.45, 0.8, 1.0],
        "INOUT_BACK_CUBIC" | "EASE_IN_AND_OUT_BACK" => [0.7, -0.4, 0.4, 1.4],
        // CSS's `ease`, what Figma plays for a custom curve that stores no handles (as motion.rs).
        "CUSTOM_CUBIC" => [0.25, 0.1, 0.25, 1.0],
        // shortcut: unknown names play as ease out; upgrade when a file stores one we do not know.
        _ => [0.0, 0.0, 0.58, 1.0],
    })
}

/// The stored control points of a custom cubic bezier (`easingFunction`), for a `CUSTOM_CUBIC`
/// action only.
fn custom_points(action: &Val) -> Option<[f64; 4]> {
    if name_of(action.get("easingType")) != Some("CUSTOM_CUBIC") {
        return None;
    }
    let [x1, y1, x2, y2] = action.get("easingFunction")?.items() else {
        return None;
    };
    Some([x1.as_f32()?, y1.as_f32()?, x2.as_f32()?, y2.as_f32()?].map(f64::from))
}

/// Figma's spring presets as (stiffness, damping) with mass 1. Estimates: the values of the
/// motion probe's stored springs, see docs/APPROXIMATIONS.md.
fn spring(easing: &str) -> Option<(f64, f64)> {
    Some(match easing {
        "GENTLE_SPRING" => (100.0, 15.0),
        "SPRING_PRESET_ONE" => (300.0, 20.0),
        "SPRING_PRESET_TWO" => (600.0, 15.0),
        "SPRING_PRESET_THREE" => (80.0, 20.0),
        // shortcut: a custom spring's constants are not on the action (no public file stores
        // them there), so it plays the GENTLE stand-in; upgrade when a file shows where they are.
        "SPRING" | "CUSTOM_SPRING" => (100.0, 15.0),
        _ => return None,
    })
}

/// Progress of a damped spring (mass 1) released from 0 toward 1, at `t` (0 to 1) of its
/// settling time, normalised to end at exactly 1. Closed form; a damping ratio of 1 or more
/// plays critically damped, as Figma does.
fn spring_progress(stiffness: f64, damping: f64, t: f64) -> f64 {
    let omega = stiffness.sqrt();
    let zeta = damping / (2.0 * omega);
    let under = zeta < 1.0;
    let wd = omega * (1.0 - zeta * zeta).max(0.0).sqrt();
    let k = if under { zeta * omega / wd } else { 0.0 };
    let step = |s: f64| {
        if under {
            1.0 - (-zeta * omega * s).exp() * ((wd * s).cos() + k * (wd * s).sin())
        } else {
            1.0 - (1.0 + omega * s) * (-omega * s).exp()
        }
    };
    // Bounds the distance to 1 at time s; both bounds only fall with time.
    let envelope = |s: f64| {
        if under {
            (1.0 + k * k).sqrt() * (-zeta * omega * s).exp()
        } else {
            (1.0 + omega * s) * (-omega * s).exp()
        }
    };
    // The settling time: the first time the envelope is under 0.1% of the travel (bisected).
    let (mut lo, mut hi) = (0.0, 100.0 / omega);
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if envelope(mid) > 1e-3 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    step(t * hi) / step(hi)
}

/// How far a transition has come at `t` (0 to 1 of its time) under the stored `easing`.
pub fn ease(easing: &str, t: f64) -> f64 {
    ease_with(easing, None, t)
}

/// [`ease`] with the action's own stored bezier control points (see [`Link::easing_points`]).
pub fn ease_with(easing: &str, points: Option<[f64; 4]>, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if let Some((stiffness, damping)) = spring(easing) {
        return spring_progress(stiffness, damping, t);
    }
    let Some([x1, y1, x2, y2]) = points
        .filter(|_| easing == "CUSTOM_CUBIC")
        .or_else(|| curve(easing))
    else {
        return t;
    };
    // Handles outside 0..=1 are clamped (as CSS does), which keeps x rising with s; y may overshoot.
    let (x1, x2) = (x1.clamp(0.0, 1.0), x2.clamp(0.0, 1.0));
    let bez = |a: f64, b: f64, s: f64| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // x rises with s for every curve above (x1, x2 within 0..=1), so bisect for the s at t.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if bez(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez(y1, y2, (lo + hi) / 2.0)
}

/// A screen change in progress: the screen left, how it moves and how far along it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    /// The screen being left.
    pub from: Guid,
    /// Figma's transition type of the link, such as `DISSOLVE` or `PUSH`.
    pub kind: &'static str,
    /// Eased progress, 0 (all of `from`) to 1 (all of the new screen).
    pub progress: f64,
}

/// Where one screen is during a transition: moved by (`dx`, `dy`) times its own width and
/// height, drawn with `alpha`, under black at `dim` opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub dx: f64,
    pub dy: f64,
    pub alpha: f64,
    pub dim: f64,
}

/// Both screens of a transition at its current progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// The screen being left.
    pub old: Pose,
    /// The screen being entered.
    pub new: Pose,
    /// Whether the old screen is drawn over the new one (the "out to" moves).
    pub old_on_top: bool,
}

impl Transition {
    /// How the two screens sit at this progress, following Figma's transition names:
    /// `DISSOLVE` fades the new screen in over the old; `MOVE_FROM_x` and `SLIDE_FROM_x` bring
    /// it in from side `x` over the old; `PUSH_FROM_x` also pushes the old one out the opposite
    /// side; `MOVE_OUT_TO_x` and `SLIDE_OUT_TO_x` move the old one off towards the side opposite
    /// `x`, uncovering the new one (Figma names the side the new screen comes from). A slide
    /// also moves the screen underneath a quarter of the way and darkens it, as Figma does.
    pub fn placement(&self) -> Placement {
        // Measured from Figma's presentation: the screen under a slide travels a quarter of
        // the frame and is darkened by up to half.
        const UNDER_TRAVEL: f64 = 0.25;
        const UNDER_DIM: f64 = 0.5;
        let still = Pose {
            dx: 0.0,
            dy: 0.0,
            alpha: 1.0,
            dim: 0.0,
        };
        let p = self.progress;
        let side = |name: &str| match name {
            "LEFT" => (-1.0, 0.0),
            "RIGHT" => (1.0, 0.0),
            "TOP" => (0.0, -1.0),
            _ => (0.0, 1.0),
        };
        let moved = |(x, y): (f64, f64), by: f64| Pose {
            dx: x * by,
            dy: y * by,
            ..still
        };
        if let Some(from) = self.kind.strip_prefix("MOVE_FROM_") {
            return Placement {
                old: still,
                new: moved(side(from), 1.0 - p),
                old_on_top: false,
            };
        }
        if let Some(from) = self.kind.strip_prefix("SLIDE_FROM_") {
            let (x, y) = side(from);
            return Placement {
                old: Pose {
                    dim: UNDER_DIM * p,
                    ..moved((-x, -y), UNDER_TRAVEL * p)
                },
                new: moved((x, y), 1.0 - p),
                old_on_top: false,
            };
        }
        if let Some(from) = self.kind.strip_prefix("PUSH_FROM_") {
            let d = side(from);
            return Placement {
                old: moved((-d.0, -d.1), p),
                new: moved(d, 1.0 - p),
                old_on_top: false,
            };
        }
        if let Some(to) = self.kind.strip_prefix("MOVE_OUT_TO_") {
            let (x, y) = side(to);
            return Placement {
                old: moved((-x, -y), p),
                new: still,
                old_on_top: true,
            };
        }
        if let Some(to) = self.kind.strip_prefix("SLIDE_OUT_TO_") {
            let (x, y) = side(to);
            return Placement {
                old: moved((-x, -y), p),
                new: Pose {
                    dim: UNDER_DIM * (1.0 - p),
                    ..moved((x, y), UNDER_TRAVEL * (1.0 - p))
                },
                old_on_top: true,
            };
        }
        // Dissolve, fade, and (shortcut) smart animate, magic move and scroll animate, which
        // would need the layers of both screens matched: all play as a cross-fade.
        Placement {
            old: still,
            new: Pose { alpha: p, ..still },
            old_on_top: false,
        }
    }
}

/// How an overlay moves in and out: its opening link's transition (an overlay closes by
/// mirroring it).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Motion {
    kind: &'static str,
    easing: &'static str,
    points: Option<[f64; 4]>,
    duration: f64,
}

/// An open overlay.
#[derive(Clone, Debug, PartialEq)]
struct Open {
    frame: Guid,
    /// The overlay whose placement setting applies: its own, or the one a swap replaced.
    style: Guid,
    at: Option<Point>,
    motion: Option<Motion>,
    /// When it opened.
    since: f64,
}

/// An overlay playing its way out; it takes no pointer.
#[derive(Clone, Debug, PartialEq)]
struct Closing {
    open: Open,
    started: f64,
}

/// An overlay as it is drawn now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayView {
    pub frame: Guid,
    /// The overlay whose placement setting applies (see [`Open`]).
    pub style: Guid,
    /// The point a manual position puts its top left on.
    pub at: Option<Point>,
    /// Figma's transition type it moves with, or `INSTANT_TRANSITION`.
    pub kind: &'static str,
    /// How far in it is: 1 shown, 0 gone (eased; a back curve can pass 1).
    pub progress: f64,
    /// Whether it still takes the pointer (false while it closes).
    pub open: bool,
}

/// Where an overlay sits at `progress` and how opaque it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayPose {
    /// How far it is moved from its place, page units.
    pub shift: Vec2,
    pub alpha: f64,
}

/// The pose of an overlay `placed` over `screen` at `progress` (1: in place), following Figma
/// (checked by playing files in Figma): a dissolve fades it in and out in place; a
/// `MOVE_FROM_x` or `SLIDE_FROM_x` brings it in from just outside the screen's edge `x`
/// (and back out to it).
pub fn overlay_pose(kind: &str, progress: f64, screen: Rect, placed: Rect) -> OverlayPose {
    let out = 1.0 - progress;
    if let Some(from) = kind
        .strip_prefix("MOVE_FROM_")
        .or_else(|| kind.strip_prefix("SLIDE_FROM_"))
    {
        // shortcut: a slide moves like a move (the screen under it stays).
        let shift = match from {
            "LEFT" => Vec2::new(-(placed.x1 - screen.x0) * out, 0.0),
            "RIGHT" => Vec2::new((screen.x1 - placed.x0) * out, 0.0),
            "TOP" => Vec2::new(0.0, -(placed.y1 - screen.y0) * out),
            _ => Vec2::new(0.0, (screen.y1 - placed.y0) * out),
        };
        return OverlayPose { shift, alpha: 1.0 };
    }
    OverlayPose {
        shift: Vec2::ZERO,
        // shortcut: smart animate, magic move and other kinds play as a dissolve.
        alpha: progress.clamp(0.0, 1.0),
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Running {
    from: Guid,
    kind: &'static str,
    easing: &'static str,
    points: Option<[f64; 4]>,
    started: f64,
    duration: f64,
}

/// Runs a prototype: the screens visited (newest last, never empty), the variants instances
/// show, and what the pointer is over or pressing. Time is in seconds, from the caller.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    history: Vec<Guid>,
    state: State,
    /// Layers with hover links under the pointer, with their shape and clips when entered:
    /// "while hovering" lasts until the pointer leaves that shape, whatever the swapped-in
    /// variant's own links are.
    hovered: Vec<(Layer, Area, Vec<Area>)>,
    /// The layer pressed, if the press started on one with click or press links.
    pressed: Option<Layer>,
    /// Temporary swaps ("while hovering", "while pressing"), by target key and trigger: the
    /// variant to go back to (`None`: the instance's own).
    reverts: Vec<(Vec<Guid>, &'static str, Option<Guid>)>,
    /// The unscrolled fraction of a unit left by the last scroll, and the frame it was for.
    scroll_rest: Option<(Vec<Guid>, Vec2)>,
    /// When the screen or the state last changed: "after delay" counts from here.
    since: f64,
    now: f64,
    /// The animated screen change a played link started, until its time is up.
    running: Option<Running>,
    /// Frames open over the screen, newest last; a new screen closes them.
    overlays: Vec<Open>,
    /// Overlays closing with their transition mirrored.
    closing: Vec<Closing>,
    /// Variables set during the session, by id; they are not drawn, so setting one is no change
    /// of screen or state.
    variables: HashMap<Guid, Value>,
}

const HOVER: &[&str] = &[
    "ON_HOVER",
    "MOUSE_ENTER",
    "MOUSE_LEAVE",
    "MOUSE_IN",
    "MOUSE_OUT",
];
const PRESS: &[&str] = &["ON_CLICK", "ON_PRESS", "MOUSE_DOWN", "MOUSE_UP", "DRAG"];

impl Player {
    pub fn new(start: Guid) -> Player {
        Player {
            history: vec![start],
            state: State::default(),
            hovered: Vec::new(),
            pressed: None,
            reverts: Vec::new(),
            scroll_rest: None,
            since: 0.0,
            now: 0.0,
            running: None,
            overlays: Vec::new(),
            closing: Vec::new(),
            variables: HashMap::new(),
        }
    }

    /// The open overlays, oldest first, each with the point a manual position puts it on.
    pub fn overlays(&self) -> impl Iterator<Item = (Guid, Option<Point>)> + '_ {
        self.overlays.iter().map(|o| (o.frame, o.at))
    }

    /// The newest open overlay, which takes the pointer.
    pub fn overlay(&self) -> Option<Guid> {
        self.overlays.last().map(|o| o.frame)
    }

    /// The placement setting that applies to the newest overlay (see [`OverlayView::style`]).
    pub fn overlay_style(&self) -> Option<Guid> {
        self.overlays.last().map(|o| o.style)
    }

    /// Where the newest overlay's manual position puts its top left.
    pub fn overlay_at(&self) -> Option<Point> {
        self.overlays.last().and_then(|o| o.at)
    }

    /// The overlays to draw at `now`, back to front: the open ones, then those still closing.
    pub fn overlay_views(&self, now: f64) -> Vec<OverlayView> {
        let view = |o: &Open, progress: f64, open: bool| OverlayView {
            frame: o.frame,
            style: o.style,
            at: o.at,
            kind: o.motion.map_or("INSTANT_TRANSITION", |m| m.kind),
            progress,
            open,
        };
        let opening = |o: &Open| match o.motion {
            Some(m) if now - o.since < m.duration => {
                ease_with(m.easing, m.points, (now - o.since) / m.duration)
            }
            _ => 1.0,
        };
        let mut out: Vec<OverlayView> = self
            .overlays
            .iter()
            .map(|o| view(o, opening(o), true))
            .collect();
        for c in &self.closing {
            if let Some(m) = c.open.motion {
                let t = (now - c.started) / m.duration;
                if (0.0..1.0).contains(&t) {
                    // Figma closes with the curve played forward and mirrored, not reversed in time.
                    out.push(view(&c.open, 1.0 - ease_with(m.easing, m.points, t), false));
                }
            }
        }
        out
    }

    /// When the last overlay animation under way ends, for a caller that repaints until then.
    pub fn motion_end(&self, now: f64) -> Option<f64> {
        let opening = self.overlays.iter().filter_map(|o| {
            let m = o.motion?;
            (now < o.since + m.duration).then_some(o.since + m.duration)
        });
        let closing = self.closing.iter().filter_map(|c| {
            let end = c.started + c.open.motion?.duration;
            (now < end).then_some(end)
        });
        opening.chain(closing).reduce(f64::max)
    }

    /// Closes the newest overlay: at once, or by playing its transition mirrored.
    fn close_top(&mut self) -> bool {
        let Some(open) = self.overlays.pop() else {
            return false;
        };
        let now = self.now;
        self.closing
            .retain(|c| c.open.motion.is_some_and(|m| now < c.started + m.duration));
        if open.motion.is_some() {
            self.closing.push(Closing { open, started: now });
        }
        true
    }

    /// The screen change in progress at `now`, if a played link's transition is animated and
    /// its time is not up.
    pub fn transition(&self, now: f64) -> Option<Transition> {
        let r = self.running.as_ref()?;
        let t = (now - r.started) / r.duration;
        (0.0..1.0).contains(&t).then(|| Transition {
            from: r.from,
            kind: r.kind,
            progress: ease_with(r.easing, r.points, t),
        })
    }

    /// When the running transition ends, for a caller that repaints until then.
    pub fn transition_end(&self) -> Option<f64> {
        self.running.as_ref().map(|r| r.started + r.duration)
    }

    /// Follows `link`'s step as [`Self::go`] does, and starts its transition when it changes
    /// the screen and is animated.
    fn go_link(&mut self, link: &Link) -> bool {
        let Some(step) = link.step.clone() else {
            return false;
        };
        let from = self.screen();
        let opens = matches!(step, Step::Overlay { .. } | Step::SwapOverlay { .. });
        let changed = self.go(step);
        if changed
            && opens
            && self.screen() == from
            && let Some(open) = self.overlays.last_mut()
        {
            open.motion = (link.transition != "INSTANT_TRANSITION" && link.duration > 0.0)
                .then_some(Motion {
                    kind: link.transition,
                    easing: link.easing,
                    points: link.easing_points,
                    duration: link.duration,
                });
        }
        if changed && self.screen() != from {
            self.running = (link.transition != "INSTANT_TRANSITION" && link.duration > 0.0)
                .then_some(Running {
                    from,
                    kind: link.transition,
                    easing: link.easing,
                    points: link.easing_points,
                    started: self.now,
                    duration: link.duration,
                });
        }
        changed
    }

    /// The screen shown.
    pub fn screen(&self) -> Guid {
        self.history[self.history.len() - 1]
    }

    /// The variants instances show now.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Whether [`Step::Back`] has somewhere to go.
    pub fn can_go_back(&self) -> bool {
        self.history.len() > 1
    }

    /// Follows `step`; returns whether the screen or the state changed.
    pub fn go(&mut self, step: Step) -> bool {
        let changed = match step {
            Step::Overlay { to, at } => {
                let open = !self.overlays.iter().any(|o| o.frame == to) && to != self.screen();
                if open {
                    self.overlays.push(Open {
                        frame: to,
                        style: to,
                        at,
                        motion: None,
                        since: self.now,
                    });
                }
                open
            }
            Step::SwapOverlay { to, at } => match self.overlays.last_mut() {
                Some(top) if top.frame == to => false,
                Some(top) => {
                    // Figma places the swapped-in overlay as the one it replaces (checked by
                    // playing files in Figma: a bottom-right overlay swaps to a bottom-right one).
                    // shortcut: the overlay it replaces goes at once; Figma may animate it out.
                    let style = top.style;
                    *top = Open {
                        frame: to,
                        style,
                        at,
                        motion: None,
                        since: self.now,
                    };
                    true
                }
                None => return self.go(Step::Navigate(to)),
            },
            Step::Close | Step::Back if !self.overlays.is_empty() => self.close_top(),
            Step::Close => false,
            Step::Navigate(to) if to != self.screen() => {
                self.history.push(to);
                self.left_screen();
                true
            }
            Step::Back if self.can_go_back() => {
                self.history.pop();
                self.left_screen();
                true
            }
            Step::Swap { target, to } => self.state.swaps.insert(target.key(), to) != Some(to),
            Step::SetVariable { variable, value } => {
                self.variables.insert(variable, value);
                false
            }
            Step::SetVariableMode { collection, mode } => {
                self.state.modes.insert(collection, mode) != Some(mode)
            }
            Step::Branch {
                condition,
                then,
                otherwise,
            } => {
                let branch = if condition.holds(&self.variables) {
                    then
                } else {
                    otherwise
                };
                let mut changed = false;
                for step in branch {
                    changed |= self.go(step);
                }
                changed
            }
            _ => false,
        };
        if changed {
            self.since = self.now;
        }
        changed
    }

    /// Back to the first screen and the document's own variants; returns whether anything
    /// changed.
    pub fn restart(&mut self) -> bool {
        let moved =
            self.can_go_back() || !self.state.swaps.is_empty() || !self.state.modes.is_empty();
        self.history.truncate(1);
        self.state = State::default();
        self.variables.clear();
        self.left_screen();
        self.since = self.now;
        moved
    }

    /// Keeps only visited screens matching `keep`, collapsing consecutive duplicates.
    ///
    /// Returns `false` (leaving `history` non-empty so [`Self::screen`] stays valid) when no
    /// visited screen remains. When the active screen is dropped, clears per-screen
    /// interaction state and resets the delay clock.
    #[must_use]
    pub fn retain_screens(&mut self, mut keep: impl FnMut(Guid) -> bool) -> bool {
        let before = self.screen();
        let mut kept = Vec::with_capacity(self.history.len());
        for &screen in &self.history {
            if keep(screen) && kept.last() != Some(&screen) {
                kept.push(screen);
            }
        }
        if kept.is_empty() {
            return false;
        }
        self.history = kept;
        if self.screen() != before {
            self.left_screen();
            self.since = self.now;
        }
        true
    }

    fn left_screen(&mut self) {
        self.running = None;
        self.overlays.clear();
        self.closing.clear();
        // A new screen starts scrolled to the top, as Figma's do by default.
        self.state.scrolls.clear();
        self.hovered.clear();
        self.pressed = None;
        self.reverts.clear();
        self.scroll_rest = None;
    }

    /// Acts on a pointer event over `screen` (its links read with this player's state);
    /// returns whether the screen or the state changed.
    pub fn pointer(&mut self, screen: &Screen, event: Pointer, now: f64) -> bool {
        self.now = now;
        // `screen` is the newest overlay's while one is open: a click outside it closes it
        // when its settings say so, and never reaches the screen below.
        if let Pointer::Up(p) = event
            && self.overlay() == Some(screen.frame)
            && screen.close_outside
            && !screen.bounds.contains(p)
        {
            self.close_top();
            self.pressed = None;
            self.since = now;
            return true;
        }
        let inside = |area: &Area, clips: &[Area], p: Point| {
            area.contains(p) && clips.iter().all(|c| c.contains(p))
        };
        let under_links = |p: Point, triggers: &[&str]| -> Vec<&Link> {
            let mut found: Vec<&Link> = Vec::new();
            for link in screen.links.iter().rev() {
                if triggers.contains(&link.trigger)
                    && inside(&link.area, &link.clips, p)
                    && !found.iter().any(|f| f.layer == link.layer)
                {
                    found.push(link);
                }
            }
            found
        };
        let under = |p: Point, triggers: &[&str]| -> Vec<Layer> {
            under_links(p, triggers)
                .into_iter()
                .map(|l| l.layer.clone())
                .collect()
        };
        let mut changed = false;
        if let Pointer::Scroll(p, delta) = event {
            return self.scroll(screen, p, delta);
        }
        match event {
            Pointer::Move(_) | Pointer::Leave => {
                let at = match event {
                    Pointer::Move(p) => Some(p),
                    _ => None,
                };
                let (stay, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.hovered)
                    .into_iter()
                    .partition(|(_, area, clips)| at.is_some_and(|p| inside(area, clips, p)));
                let left: Vec<Layer> = gone.into_iter().map(|(l, _, _)| l).collect();
                let entered: Vec<(Layer, Area, Vec<Area>)> = at
                    .map(|p| under_links(p, HOVER))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|l| !stay.iter().any(|(s, _, _)| *s == l.layer))
                    .map(|l| (l.layer.clone(), l.area, l.clips.clone()))
                    .collect();
                self.hovered = stay;
                self.hovered.extend(entered.iter().cloned());
                let entered: Vec<Layer> = entered.into_iter().map(|(l, _, _)| l).collect();
                for layer in &left {
                    changed |= self.revert(layer, "ON_HOVER", screen);
                    changed |= self.run(screen, layer, "MOUSE_LEAVE", false);
                    changed |= self.run(screen, layer, "MOUSE_OUT", false);
                }
                for layer in &entered {
                    changed |= self.run(screen, layer, "MOUSE_ENTER", false);
                    changed |= self.run(screen, layer, "MOUSE_IN", false);
                    changed |= self.run(screen, layer, "ON_HOVER", true);
                }
            }
            Pointer::Down(p) => {
                self.pressed = under(p, PRESS).into_iter().next();
                if let Some(layer) = self.pressed.clone() {
                    changed |= self.run(screen, &layer, "MOUSE_DOWN", false);
                    changed |= self.run(screen, &layer, "ON_PRESS", true);
                }
            }
            Pointer::Scroll(..) => {}
            Pointer::Up(p) => {
                let pressed = self.pressed.take();
                if let Some(layer) = &pressed {
                    changed |= self.revert(layer, "ON_PRESS", screen);
                }
                if let Some(layer) = under(p, PRESS).into_iter().next() {
                    changed |= self.run(screen, &layer, "MOUSE_UP", false);
                    if pressed.as_ref() == Some(&layer) {
                        changed |= self.run(screen, &layer, "ON_CLICK", false);
                        changed |= self.run(screen, &layer, "DRAG", false);
                    }
                }
            }
        }
        changed
    }

    /// The front-most frame under `p` that can still move by `delta` (an inner frame at its
    /// end lets an outer one scroll), with its offset now and its largest offset.
    fn scroller_for<'s>(
        &self,
        screen: &'s Screen,
        p: Point,
        delta: Vec2,
    ) -> Option<ScrollTarget<'s>> {
        screen.scrollers.iter().rev().find_map(|scroller| {
            if !(scroller.area.contains(p) && scroller.clips.iter().all(|c| c.contains(p))) {
                return None;
            }
            let at = self
                .state
                .scrolls
                .get(&scroller.layer.key())
                .copied()
                .unwrap_or((0, 0));
            let max = scroller.max();
            let can = |d: f64, a: i32, m: i32| (d > 0.0 && a < m) || (d < 0.0 && a > 0);
            (can(delta.x, at.0, max.0) || can(delta.y, at.1, max.1)).then_some((scroller, at, max))
        })
    }

    /// Whether a scroll by `delta` over `p` goes to a frame of `screen` (else the view pans).
    pub fn takes_scroll(&self, screen: &Screen, p: Point, delta: Vec2) -> bool {
        self.scroller_for(screen, p, delta).is_some()
    }

    /// Scrolls the frame [`Player::scroller_for`] finds; fractions of a unit add up over
    /// events (smooth scrolling sends small steps). Returns whether the offset changed.
    fn scroll(&mut self, screen: &Screen, p: Point, delta: Vec2) -> bool {
        let Some((scroller, (x, y), (mx, my))) = self.scroller_for(screen, p, delta) else {
            return false;
        };
        let key = scroller.layer.key();
        let rest = match &self.scroll_rest {
            Some((k, rest)) if *k == key => *rest,
            _ => Vec2::ZERO,
        };
        let want = Vec2::new(f64::from(x), f64::from(y)) + rest + delta;
        let next = (
            want.x.round().clamp(0.0, f64::from(mx)) as i32,
            want.y.round().clamp(0.0, f64::from(my)) as i32,
        );
        let left = want - Vec2::new(f64::from(next.0), f64::from(next.1));
        self.scroll_rest = Some((
            key.clone(),
            Vec2::new(left.x.clamp(-0.5, 0.5), left.y.clamp(-0.5, 0.5)),
        ));
        if next == (x, y) {
            return false;
        }
        if next == (0, 0) {
            self.state.scrolls.remove(&key);
        } else {
            self.state.scrolls.insert(key, next);
        }
        true
    }

    /// Fires the first "after delay" link of `screen` that is due at `now`; returns whether
    /// the screen or the state changed.
    pub fn tick(&mut self, screen: &Screen, now: f64) -> bool {
        self.now = now;
        let due = screen
            .links
            .iter()
            .filter(|l| l.trigger == "AFTER_TIMEOUT" && l.step.is_some())
            .find(|l| now - self.since >= l.delay);
        due.is_some_and(|link| self.go_link(link))
    }

    /// When the next "after delay" link of `screen` is due, if it has any.
    pub fn next_due(&self, screen: &Screen) -> Option<f64> {
        screen
            .links
            .iter()
            .filter(|l| l.trigger == "AFTER_TIMEOUT" && l.step.is_some())
            .map(|l| self.since + l.delay)
            .reduce(f64::min)
    }

    /// Runs the played links of `layer` for `trigger`; `temporary` swaps are undone by
    /// [`Player::revert`].
    fn run(
        &mut self,
        screen: &Screen,
        layer: &Layer,
        trigger: &'static str,
        temporary: bool,
    ) -> bool {
        let links: Vec<&Link> = screen
            .links
            .iter()
            .filter(|l| l.trigger == trigger && &l.layer == layer && l.step.is_some())
            .collect();
        let mut changed = false;
        for link in links {
            if temporary && let Some(Step::Swap { target, .. }) = &link.step {
                let key = target.key();
                if !self
                    .reverts
                    .iter()
                    .any(|(k, t, _)| *k == key && *t == trigger)
                {
                    let before = self.state.swaps.get(&key).copied();
                    self.reverts.push((key, trigger, before));
                }
            }
            changed |= self.go_link(link);
        }
        changed
    }

    /// Undoes the temporary swaps `layer`'s `trigger` links made.
    fn revert(&mut self, layer: &Layer, trigger: &'static str, screen: &Screen) -> bool {
        let targets: Vec<Vec<Guid>> = screen
            .links
            .iter()
            .filter(|l| &l.layer == layer)
            .filter_map(|l| match &l.step {
                Some(Step::Swap { target, .. }) => Some(target.key()),
                _ => None,
            })
            .chain(std::iter::once(layer.key()))
            .collect();
        let mut changed = false;
        self.reverts.retain(|(key, t, before)| {
            if *t != trigger || !targets.contains(key) {
                return true;
            }
            match before {
                Some(v) => changed |= self.state.swaps.insert(key.clone(), *v) != Some(*v),
                None => changed |= self.state.swaps.remove(key).is_some(),
            }
            false
        });
        if changed {
            self.since = self.now;
        }
        changed
    }
}

/// The triggers the player acts on.
pub const TRIGGERS: &[&str] = &[
    "ON_CLICK",
    "ON_HOVER",
    "ON_PRESS",
    "MOUSE_ENTER",
    "MOUSE_LEAVE",
    // Older names of mouse enter and leave.
    "MOUSE_IN",
    "MOUSE_OUT",
    "MOUSE_DOWN",
    "MOUSE_UP",
    "AFTER_TIMEOUT",
    "DRAG",
];

/// What a stored action is resolved against while its step is read.
struct Scope<'a> {
    doc: &'a Document,
    state: &'a State,
    definitions: &'a Arc<resolve::Definitions>,
    variants: &'a mut HashMap<Vec<Guid>, Option<Guid>>,
}

/// The kind a stored action plays as, named as [`Link::action`] names it.
fn kind_of(action: &Val, destination: Option<Guid>) -> &'static str {
    let connection = name_of(action.get("connectionType")).unwrap_or(if destination.is_some() {
        "INTERNAL_NODE"
    } else {
        "NONE"
    });
    if connection == "INTERNAL_NODE" {
        name_of(action.get("navigationType")).unwrap_or("NAVIGATE")
    } else {
        connection
    }
}

/// The step a stored action of `layer` plays on `trigger`; `None` when the player does not play
/// it.
fn step_of(
    scope: &mut Scope,
    layer: &Layer,
    bounds: Rect,
    trigger: &'static str,
    action: &Val,
    kind: &str,
    destination: Option<Guid>,
) -> Option<Step> {
    let doc = scope.doc;
    match kind {
        "NAVIGATE" => destination.filter(|d| shown(doc, *d)).map(Step::Navigate),
        "BACK" => Some(Step::Back),
        "CLOSE" => Some(Step::Close),
        // A hover overlay lasts only while the pointer is over the layer; that is not played,
        // so it stays listed and counted.
        "OVERLAY" | "SWAP" if !HOVER.contains(&trigger) => {
            let at = action.get("overlayRelativePosition").and_then(|p| {
                Some(Point::new(
                    bounds.x0 + f64::from(p.num("x")?),
                    bounds.y0 + f64::from(p.num("y")?),
                ))
            });
            destination.filter(|d| shown(doc, *d)).map(|to| {
                if kind == "SWAP" {
                    Step::SwapOverlay { to, at }
                } else {
                    Step::Overlay { to, at }
                }
            })
        }
        "SWAP_STATE" => destination.and_then(|to| {
            let (target, to) = swap_target(
                doc,
                scope.state,
                scope.definitions,
                scope.variants,
                layer,
                to,
            )?;
            Some(Step::Swap { target, to })
        }),
        "SET_VARIABLE" => set_variable_step(doc, action),
        "SET_VARIABLE_MODE" => set_variable_mode_step(doc, action),
        "CONDITIONAL" => conditional_step(scope, layer, bounds, trigger, action),
        _ => None,
    }
}

/// The step of a "Set variable" action: the variable and the literal it is set to.
fn set_variable_step(doc: &Document, action: &Val) -> Option<Step> {
    if action.path(&["targetVariable", "nodeFieldAlias"]).is_some() {
        return None;
    }
    let variable = action
        .get("targetVariableID")
        .or_else(|| action.path(&["targetVariable", "id", "guid"]))
        .and_then(Val::as_guid)?;
    if doc.node(variable).is_none_or(|n| n.kind != "VARIABLE") {
        return None;
    }
    let value = Tokens::new(doc).resolve(action.get("targetVariableData")?, None)?;
    Some(Step::SetVariable { variable, value })
}

/// The step of a "Set variable mode" action: the collection and the mode it switches to, when the
/// file has the collection and the mode is one of its modes.
fn set_variable_mode_step(doc: &Document, action: &Val) -> Option<Step> {
    let collection = action
        .path(&["targetVariableSetID", "guid"])
        .and_then(Val::as_guid)?;
    let mode = action.get("targetVariableModeID").and_then(Val::as_guid)?;
    let set = doc.node(collection).filter(|n| n.kind == "VARIABLE_SET")?;
    set.data
        .get("variableSetModes")?
        .items()
        .iter()
        .any(|m| m.get("id").and_then(Val::as_guid) == Some(mode))
        .then_some(Step::SetVariableMode { collection, mode })
}

/// The step of a conditional action: its first branch runs when its condition holds, and a
/// second branch without a condition runs otherwise. Any other shape is not played.
fn conditional_step(
    scope: &mut Scope,
    layer: &Layer,
    bounds: Rect,
    trigger: &'static str,
    action: &Val,
) -> Option<Step> {
    let (then, otherwise) = match action.get("conditionalActions")?.items() {
        [then] => (then, None),
        [then, otherwise] if otherwise.get("condition").is_none() => (then, Some(otherwise)),
        _ => return None,
    };
    let tokens = Tokens::new(scope.doc);
    let condition = condition_test(scope.doc, &tokens, then.get("condition")?, 1)?;
    let then = steps_of(scope, layer, bounds, trigger, then.get("actions")?.items())?;
    let otherwise = match otherwise {
        Some(branch) => steps_of(
            scope,
            layer,
            bounds,
            trigger,
            branch.get("actions")?.items(),
        )?,
        None => Vec::new(),
    };
    Some(Step::Branch {
        condition,
        then,
        otherwise,
    })
}

/// The steps of a branch's actions, in order; `None` when one of them is not played.
fn steps_of(
    scope: &mut Scope,
    layer: &Layer,
    bounds: Rect,
    trigger: &'static str,
    actions: &[Val],
) -> Option<Vec<Step>> {
    actions
        .iter()
        .map(|a| {
            let destination = a.get("transitionNodeID").and_then(Val::as_guid);
            let kind = kind_of(a, destination);
            step_of(scope, layer, bounds, trigger, a, kind, destination)
        })
        .collect()
}

/// Whether `current` (the variable's value, `None` when it has none) stands in `comparison` to
/// `operand`. An ordering comparison holds only between two numbers.
fn comparison_holds(comparison: Comparison, current: Option<&Value>, operand: &Value) -> bool {
    match (comparison, current, operand) {
        (Comparison::Equals, current, operand) => current == Some(operand),
        (Comparison::NotEquals, current, operand) => current != Some(operand),
        (Comparison::LessThan, Some(Value::Float(a)), Value::Float(b)) => a < b,
        (Comparison::LessOrEqual, Some(Value::Float(a)), Value::Float(b)) => a <= b,
        (Comparison::GreaterThan, Some(Value::Float(a)), Value::Float(b)) => a > b,
        (Comparison::GreaterOrEqual, Some(Value::Float(a)), Value::Float(b)) => a >= b,
        _ => false,
    }
}

/// The test a condition says, for playback: an `EQUALS`, `NOT_EQUAL` or ordering expression of a
/// variable alias and a literal (an ordering one only with a number), or `AND` and `OR` of two or
/// more tests and `NOT` of one. `depth` is this condition's level (the top one is 1); nesting past
/// `MAX_CONDITION_DEPTH` is not played. `None` for a condition playback cannot evaluate.
fn condition_test(doc: &Document, tokens: &Tokens, node: &Val, depth: usize) -> Option<Test> {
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
        if doc.node(variable).is_none_or(|n| n.kind != "VARIABLE") {
            return None;
        }
        let operand = tokens.resolve(rhs, None)?;
        if comparison.orders_numbers() && !matches!(operand, Value::Float(_)) {
            return None;
        }
        return Some(Test::Compare {
            variable,
            comparison,
            operand,
            default: variable_default(tokens, variable),
        });
    }
    let nested = |list: &[Val]| -> Option<Vec<Test>> {
        list.iter()
            .map(|x| condition_test(doc, tokens, x, depth + 1))
            .collect()
    };
    Some(match (function, arguments) {
        ("AND", list) if list.len() >= 2 => Test::And(nested(list)?),
        ("OR", list) if list.len() >= 2 => Test::Or(nested(list)?),
        ("NOT", [inner]) => Test::Not(Box::new(condition_test(doc, tokens, inner, depth + 1)?)),
        _ => return None,
    })
}

/// A variable's value in the document, before the session sets it.
fn variable_default(tokens: &Tokens, variable: Guid) -> Option<Value> {
    let stored = tokens.variables().find(|v| v.id == variable)?;
    tokens.resolve(&stored.values.first()?.data, None)
}

/// The instance a "change to `to`" on `layer` swaps, as in Figma: the layer or the nearest
/// instance around it whose current variant is in the same component set as `to`.
/// Returns the instance and the variant it is to show.
fn swap_target(
    doc: &Document,
    state: &State,
    definitions: &Arc<resolve::Definitions>,
    variants: &mut HashMap<Vec<Guid>, Option<Guid>>,
    layer: &Layer,
    to: Guid,
) -> Option<(Layer, Guid)> {
    let set = doc.node(to)?.parent?;
    // Many links share the instances around them: each one's variant is resolved once a read.
    let mut variant = |candidate: &Layer| -> Option<Guid> {
        let key = candidate.key();
        if let Some(swapped) = state.swaps.get(&key) {
            return Some(*swapped);
        }
        *variants.entry(key).or_insert_with(|| match candidate {
            Layer::Node(id) => {
                let node = doc.node(*id)?;
                (node.kind == "INSTANCE").then(|| resolve::symbol_id(&node.data))?
            }
            Layer::Path(path) => {
                let resolved = resolve::resolve_path_with(doc, definitions, path).ok()?;
                (resolved.data.text("type") == Some("INSTANCE"))
                    .then(|| resolve::symbol_id(&resolved.data))?
            }
        })
    };
    let mut candidates = Vec::new();
    let mut outer = match layer {
        Layer::Node(id) => Some(*id),
        Layer::Path(path) => {
            let keys = path.keys();
            for n in (1..=keys.len()).rev() {
                let mut guids = vec![path.instance()];
                guids.extend(&keys[..n]);
                candidates.extend(InstancePath::new(guids).map(Layer::Path));
            }
            Some(path.instance())
        }
    };
    let mut seen = HashSet::new();
    while let Some(id) = outer.filter(|id| seen.insert(*id)) {
        candidates.push(Layer::Node(id));
        outer = doc.node(id).and_then(|n| n.parent);
    }
    let mut set_of = |c: &Layer| variant(c).and_then(|v| doc.node(v)?.parent);
    if let Some(found) = candidates.iter().find(|c| set_of(c) == Some(set)) {
        return Some((found.clone(), to));
    }
    // The link may name a variant of another copy of the set (a library republished as a
    // new set): as Figma does, take the variant with the same properties in the candidate's
    // own set.
    let wanted = variant_props(&doc.node(to)?.name);
    candidates.into_iter().find_map(|c| {
        let own = set_of(&c)?;
        let same = doc.children(own).iter().find(|v| {
            doc.node(**v)
                .is_some_and(|n| variant_props(&n.name) == wanted)
        })?;
        Some((c, *same))
    })
}

/// A variant's name as its property assignments ("Size=L, State=Hover"), order-free.
fn variant_props(name: &str) -> Vec<(String, String)> {
    let mut props: Vec<(String, String)> = name
        .split(',')
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect();
    props.sort();
    props
}

/// A layer with interactions, as an [`Inspect::Links`] walk found it.
pub(crate) struct Found {
    layer: Layer,
    area: Area,
    clips: Vec<Area>,
    data: Val,
}

impl Ctx<'_> {
    /// Records `node` when it has interactions; `path` is its override path inside
    /// `self.outer`, `None` for a document node.
    pub(crate) fn found_link(
        &mut self,
        node: &Node,
        path: Option<&[Guid]>,
        world: Affine,
        data: &Val,
    ) {
        if interactions(self.doc, data).is_empty() {
            return;
        }
        let layer = match (path, self.outer) {
            (None, _) => Layer::Node(node.id),
            (Some(keys), Some(outer)) => {
                match InstancePath::new(
                    std::iter::once(outer).chain(keys.iter().copied()).collect(),
                ) {
                    Some(path) => Layer::Path(path),
                    None => return,
                }
            }
            (Some(_), None) => return,
        };
        let (width, height) = size(data);
        let area = Area {
            transform: world,
            width,
            height,
        };
        // A layer wholly outside a clipping frame is not drawn, so it has no link to click.
        let bounds = area.bounds();
        if self
            .clips
            .iter()
            .any(|c| c.bounds().intersect(bounds).area() <= 0.0 && !bounds.is_zero_area())
        {
            return;
        }
        self.found.push(Found {
            layer,
            area,
            clips: self.clips.clone(),
            data: data.clone(),
        });
    }
}

/// The interactions of a layer; an instance without its own uses its component's.
fn interactions<'a>(doc: &'a Document, data: &'a Val) -> &'a [Val] {
    if let Some(own) = data.get("prototypeInteractions") {
        return own.items();
    }
    if data.text("type") == Some("INSTANCE")
        && let Some(component) = resolve::symbol_id(data).and_then(|id| doc.node(id))
    {
        return component
            .data
            .get("prototypeInteractions")
            .map_or(&[], Val::items);
    }
    &[]
}

/// A stored enum value's name.
fn name_of(value: Option<&Val>) -> Option<&'static str> {
    match value? {
        Val::Enum(name) => Some(name),
        _ => None,
    }
}
