//! "Set variable mode" in Preview: a played action switches its collection's mode for the rest
//! of the session, ahead of the modes the frames set, and a restart drops it. Documents are built
//! in the test.
mod common;

use common::{document, id, node, obj, paint, pixel, size};
use figstudio_fig::{Document, Node, Val, intern};
use figstudio_render::kurbo::Point;
use figstudio_render::prototype::{Player, Pointer, Screen};
use figstudio_render::{Renderer, Viewport};
use std::sync::Arc;
use vello_cpu::kurbo::Affine;

const CANVAS: u32 = 1;
const START: u32 = 2;
const BUTTON: u32 = 3;
const YES: u32 = 4;
const YES_RECT: u32 = 5;
const SET: u32 = 300;
const VARIABLE: u32 = 100;
const LIGHT: u32 = 301;
const DARK: u32 = 302;
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn name(value: &str) -> Val {
    Val::Enum(intern(value))
}

fn guid(n: u32) -> Val {
    id(n).to_val()
}

/// A colour as a variable stores it in one mode.
fn colour(r: f64, g: f64, b: f64) -> Val {
    obj(&[(
        "value",
        obj(&[(
            "colorValue",
            obj(&[
                ("r", Val::Float(r)),
                ("g", Val::Float(g)),
                ("b", Val::Float(b)),
                ("a", Val::Float(1.0)),
            ]),
        )]),
    )])
}

/// The colour variable VARIABLE in collection SET: green in LIGHT, blue in DARK.
fn colour_variable() -> Vec<Node> {
    let mut variable = node(VARIABLE, 0, "VARIABLE");
    variable.parent = None;
    variable
        .data
        .set("variableSetID", obj(&[("guid", guid(SET))]));
    variable.data.set("variableResolvedType", name("COLOR"));
    let values = [
        (LIGHT, colour(0.0, 1.0, 0.0)),
        (DARK, colour(0.0, 0.0, 1.0)),
    ]
    .into_iter()
    .map(|(mode, value)| obj(&[("modeID", guid(mode)), ("variableData", value)]))
    .collect();
    variable
        .data
        .set("variableDataValues", obj(&[("entries", Val::Arr(values))]));
    let mut set = node(SET, 0, "VARIABLE_SET");
    set.parent = None;
    set.data.set(
        "variableSetModes",
        Val::Arr(
            [(LIGHT, "Light"), (DARK, "Dark")]
                .into_iter()
                .enumerate()
                .map(|(i, (mode, mode_name))| {
                    obj(&[
                        ("id", guid(mode)),
                        ("name", Val::Str(mode_name.into())),
                        ("sortPosition", Val::Str(format!("{i}"))),
                    ])
                })
                .collect(),
        ),
    );
    vec![variable, set]
}

/// A 20 x 20 rectangle at the origin of `parent`, filled by the colour variable, with its
/// prototype interactions when given.
fn bound(n: u32, parent: u32, interactions: Option<Val>) -> Node {
    let mut r = node(n, parent, "RECTANGLE");
    r.data.set("size", size(20.0, 20.0));
    let mut paints = paint(1.0, 1.0, 1.0);
    if let Val::Arr(p) = &mut paints {
        let alias = obj(&[("guid", guid(VARIABLE))]);
        p[0].set("colorVar", obj(&[("value", obj(&[("alias", alias)]))]));
    }
    r.data.set("fillPaints", paints);
    if let Some(interactions) = interactions {
        r.data.set("prototypeInteractions", interactions);
    }
    r
}

/// An 80 x 80 frame on the canvas, explicitly in `mode` of the collection when given.
fn frame(n: u32, mode: Option<u32>) -> Node {
    let mut f = node(n, CANVAS, "FRAME");
    f.data.set("size", size(80.0, 80.0));
    if let Some(mode) = mode {
        let entry = obj(&[
            ("variableSetID", obj(&[("guid", guid(SET))])),
            ("variableModeID", guid(mode)),
        ]);
        f.data.set(
            "variableModeBySetMap",
            obj(&[("entries", Val::Arr(vec![entry]))]),
        );
    }
    f
}

/// "Navigate" to frame `to`.
fn navigate(to: u32) -> Val {
    obj(&[
        ("transitionNodeID", guid(to)),
        ("connectionType", name("INTERNAL_NODE")),
        ("navigationType", name("NAVIGATE")),
        ("transitionType", name("INSTANT_TRANSITION")),
    ])
}

/// "Set variable mode": collection SET takes `mode`.
fn set_mode(mode: u32) -> Val {
    obj(&[
        ("connectionType", name("SET_VARIABLE_MODE")),
        ("targetVariableSetID", obj(&[("guid", guid(SET))])),
        ("targetVariableModeID", guid(mode)),
    ])
}

/// A click on the button that runs `actions` in order.
fn on_click(actions: Vec<Val>) -> Val {
    Val::Arr(vec![obj(&[
        ("id", guid(9000)),
        ("event", obj(&[("interactionType", name("ON_CLICK"))])),
        ("actions", Val::Arr(actions)),
    ])])
}

/// Frame START (in `start_mode` when given) with a button running `actions` on click and the
/// colour variable on it; frame YES with the colour variable on it too.
fn doc(actions: Vec<Val>, start_mode: Option<u32>) -> Document {
    let mut nodes = vec![
        node(CANVAS, 0, "CANVAS"),
        frame(START, start_mode),
        bound(BUTTON, START, Some(on_click(actions))),
        frame(YES, None),
        bound(YES_RECT, YES, None),
    ];
    nodes.extend(colour_variable());
    document(nodes)
}

/// Clicks the button on START; returns the player and the screen it clicked on.
fn click(doc: &Document) -> (Player, Screen) {
    let mut player = Player::new(id(START));
    let screen = Screen::read(&mut Renderer::new(), doc, id(START));
    let at = Point::new(10.0, 10.0);
    player.pointer(&screen, Pointer::Down(at), 0.0);
    player.pointer(&screen, Pointer::Up(at), 0.1);
    (player, screen)
}

/// The top-left pixel of `root` drawn in the prototype state of `player`.
fn drawn(doc: &Document, root: u32, player: &Player) -> [u8; 4] {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    renderer.prototype = Arc::new(player.state().clone());
    let viewport = Viewport {
        width: 80,
        height: 80,
        transform: Affine::IDENTITY,
        background: None,
    };
    let frame = renderer.render(doc, id(root), &viewport);
    let px = frame.pixmap.data_as_u8_slice();
    pixel(px, 10, 10).try_into().unwrap()
}

#[test]
fn a_set_variable_mode_switches_the_colour_variables_for_the_rest_of_the_session() {
    let document = doc(vec![set_mode(DARK)], None);
    let before = Player::new(id(START));
    assert_eq!(
        drawn(&document, START, &before),
        GREEN,
        "the Light mode before"
    );
    let (player, screen) = click(&document);
    assert_eq!(screen.skipped(), 0, "the action is played, not counted");
    assert_eq!(
        drawn(&document, START, &player),
        BLUE,
        "the Dark mode after it"
    );
}

#[test]
fn a_reaction_that_navigates_and_sets_a_mode_does_both() {
    let document = doc(vec![navigate(YES), set_mode(DARK)], None);
    let (player, screen) = click(&document);
    assert_eq!(screen.skipped(), 0, "both actions are played");
    assert_eq!(player.screen(), id(YES), "the navigate happens");
    assert_eq!(
        drawn(&document, YES, &player),
        BLUE,
        "and the mode is switched"
    );
}

#[test]
fn a_restart_drops_the_mode_the_session_set() {
    let document = doc(vec![set_mode(DARK)], None);
    let (mut player, _) = click(&document);
    assert_eq!(drawn(&document, START, &player), BLUE);
    assert!(player.restart(), "restarting a switched session changes it");
    assert_eq!(
        drawn(&document, START, &player),
        GREEN,
        "back to the Light mode"
    );
}

#[test]
fn a_mode_the_session_sets_beats_the_mode_a_frame_sets() {
    let document = doc(vec![set_mode(LIGHT)], Some(DARK));
    let before = Player::new(id(START));
    assert_eq!(
        drawn(&document, START, &before),
        BLUE,
        "the frame's own Dark mode"
    );
    let (player, _) = click(&document);
    assert_eq!(
        drawn(&document, START, &player),
        GREEN,
        "the session's Light mode wins"
    );
}
