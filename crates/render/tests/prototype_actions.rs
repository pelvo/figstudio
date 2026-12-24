//! Prototype actions that run in order: a click sets a variable, and a conditional takes the
//! branch its variable picks. Documents are built in the test.
mod common;

use common::{document, node, obj};
use figstudio_fig::{Document, Val, intern};
use figstudio_render::Renderer;
use figstudio_render::kurbo::Point;
use figstudio_render::prototype::{Player, Pointer, Screen};

const CANVAS: u32 = 1;
const START: u32 = 2;
const BUTTON: u32 = 3;
const YES: u32 = 4;
const NO: u32 = 5;
const SET: u32 = 10;
const MODE: u32 = 11;
const SHOW: u32 = 12;
const OTHER: u32 = 13;

fn name(value: &str) -> Val {
    Val::Enum(intern(value))
}

fn guid(n: u32) -> Val {
    common::id(n).to_val()
}

/// A boolean variable's stored value, as Figma stores it.
fn boolean(value: bool) -> Val {
    obj(&[
        ("value", obj(&[("boolValue", Val::Bool(value))])),
        ("dataType", name("BOOLEAN")),
        ("resolvedDataType", name("BOOLEAN")),
    ])
}

/// A number variable's stored value, as Figma stores it.
fn number(value: f64) -> Val {
    obj(&[
        ("value", obj(&[("floatValue", Val::Float(value))])),
        ("dataType", name("FLOAT")),
        ("resolvedDataType", name("FLOAT")),
    ])
}

/// "Set variable": `SHOW` takes `value`.
fn set_show(value: bool) -> Val {
    obj(&[
        ("connectionType", name("SET_VARIABLE")),
        ("targetVariableID", guid(SHOW)),
        ("targetVariableData", boolean(value)),
    ])
}

fn navigate(to: u32) -> Val {
    obj(&[
        ("transitionNodeID", guid(to)),
        ("connectionType", name("INTERNAL_NODE")),
        ("navigationType", name("NAVIGATE")),
        ("transitionType", name("INSTANT_TRANSITION")),
    ])
}

/// A condition comparing `SHOW` with `true` by `function` (`EQUALS` is the one played).
fn show_is(function: &str) -> Val {
    compare_show(function, boolean(true))
}

/// A condition comparing `SHOW` with `operand` by `function`.
fn compare_show(function: &str, operand: Val) -> Val {
    let alias = obj(&[("value", obj(&[("alias", obj(&[("guid", guid(SHOW))]))]))]);
    obj(&[
        (
            "value",
            obj(&[(
                "expressionValue",
                obj(&[
                    ("expressionFunction", name(function)),
                    ("expressionArguments", Val::Arr(vec![alias, operand])),
                ]),
            )]),
        ),
        ("dataType", name("EXPRESSION")),
        ("resolvedDataType", name("BOOLEAN")),
    ])
}

/// "Conditional": when `condition` holds, navigate to YES, otherwise to NO.
fn branch(condition: Val) -> Val {
    obj(&[
        ("connectionType", name("CONDITIONAL")),
        (
            "conditionalActions",
            Val::Arr(vec![
                obj(&[
                    ("condition", condition),
                    ("actions", Val::Arr(vec![navigate(YES)])),
                ]),
                obj(&[("actions", Val::Arr(vec![navigate(NO)]))]),
            ]),
        ),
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

/// Frame START with a button running `actions` on click, frames YES and NO, and the boolean
/// variable SHOW stored as `stored` in its only mode.
fn doc(actions: Vec<Val>, stored: bool) -> Document {
    stored_doc(actions, "BOOLEAN", boolean(stored))
}

/// `doc` with SHOW typed `resolved` and holding `data`.
fn stored_doc(actions: Vec<Val>, resolved: &str, data: Val) -> Document {
    let mut button = node(BUTTON, START, "RECTANGLE");
    button.data.set("prototypeInteractions", on_click(actions));
    let mut collection = node(SET, CANVAS, "VARIABLE_SET");
    collection.data.set(
        "variableSetModes",
        Val::Arr(vec![obj(&[
            ("id", guid(MODE)),
            ("name", Val::Str("Default".into())),
            ("sortPosition", Val::Str("a".into())),
        ])]),
    );
    let mut variable = node(SHOW, CANVAS, "VARIABLE");
    variable.data.set("variableSetID", guid(SET));
    variable.data.set("variableResolvedType", name(resolved));
    variable.data.set(
        "variableDataValues",
        obj(&[(
            "entries",
            Val::Arr(vec![obj(&[("modeID", guid(MODE)), ("variableData", data)])]),
        )]),
    );
    document(vec![
        node(CANVAS, 0, "CANVAS"),
        node(START, CANVAS, "FRAME"),
        button,
        node(YES, CANVAS, "FRAME"),
        node(NO, CANVAS, "FRAME"),
        collection,
        variable,
    ])
}

/// Clicks the button on START; returns the player and the screen it clicked on.
fn click_button(doc: &Document) -> (Player, Screen) {
    let mut player = Player::new(common::id(START));
    let screen = Screen::read(&mut Renderer::new(), doc, common::id(START));
    let at = Point::new(20.0, 20.0);
    player.pointer(&screen, Pointer::Down(at), 0.0);
    player.pointer(&screen, Pointer::Up(at), 0.1);
    (player, screen)
}

#[test]
fn a_click_sets_a_variable_then_the_conditional_takes_the_branch_it_picks() {
    let (player, screen) =
        click_button(&doc(vec![set_show(true), branch(show_is("EQUALS"))], false));
    assert_eq!(
        screen.links.len(),
        2,
        "both actions of the click are listed"
    );
    assert_eq!(screen.skipped(), 0, "both actions are played");
    assert_eq!(
        player.screen(),
        common::id(YES),
        "the true branch goes to YES"
    );
}

#[test]
fn a_structured_variable_target_is_played_inside_a_condition() {
    let set = obj(&[
        ("connectionType", name("SET_VARIABLE")),
        (
            "targetVariable",
            obj(&[("id", obj(&[("guid", guid(SHOW))]))]),
        ),
        ("targetVariableData", boolean(true)),
    ]);
    let trigger = obj(&[
        ("connectionType", name("CONDITIONAL")),
        (
            "conditionalActions",
            Val::Arr(vec![
                obj(&[
                    ("condition", show_is("NOT_EQUAL")),
                    ("actions", Val::Arr(vec![set])),
                ]),
                obj(&[("actions", Val::Arr(vec![]))]),
            ]),
        ),
    ]);
    let (player, screen) = click_button(&doc(vec![trigger, branch(show_is("EQUALS"))], false));
    assert_eq!(screen.skipped(), 0);
    assert_eq!(player.screen(), common::id(YES));
}

#[test]
fn a_conditional_reads_the_variable_as_the_document_stores_it_until_a_set() {
    let (player, _) = click_button(&doc(vec![branch(show_is("EQUALS"))], false));
    assert_eq!(player.screen(), common::id(NO));
    let (player, _) = click_button(&doc(vec![branch(show_is("EQUALS"))], true));
    assert_eq!(player.screen(), common::id(YES));
}

#[test]
fn a_not_equal_conditional_navigates_only_when_the_variable_differs() {
    let (player, _) = click_button(&doc(vec![branch(show_is("NOT_EQUAL"))], true));
    assert_eq!(
        player.screen(),
        common::id(NO),
        "true equals true: else branch"
    );
    let (player, _) = click_button(&doc(vec![branch(show_is("NOT_EQUAL"))], false));
    assert_eq!(player.screen(), common::id(YES), "false differs from true");
}

#[test]
fn a_conditional_it_cannot_read_is_listed_and_counted_not_played() {
    let (player, screen) = click_button(&doc(vec![branch(show_is("GREATER_THAN"))], false));
    assert_eq!(screen.skipped(), 1, "the unreadable conditional is counted");
    assert_eq!(player.screen(), common::id(START), "and not played");
}

#[test]
fn a_set_variable_mode_is_played_and_one_for_a_mode_the_collection_lacks_is_counted() {
    let set_mode = |mode: u32| {
        obj(&[
            ("connectionType", name("SET_VARIABLE_MODE")),
            ("targetVariableSetID", obj(&[("guid", guid(SET))])),
            ("targetVariableModeID", guid(mode)),
        ])
    };
    let (player, screen) = click_button(&doc(vec![set_mode(MODE)], false));
    assert_eq!(screen.links.len(), 1, "the action is listed");
    assert_eq!(screen.skipped(), 0, "a mode the collection has is played");
    assert_eq!(
        player.screen(),
        common::id(START),
        "playing it does not navigate"
    );
    let (player, screen) = click_button(&doc(vec![set_mode(SHOW)], false));
    assert_eq!(
        screen.skipped(),
        1,
        "a mode the collection lacks is counted"
    );
    assert_eq!(player.screen(), common::id(START), "and not played");
}

#[test]
fn a_set_variable_of_something_that_is_not_a_variable_is_counted_not_played() {
    let not_a_variable = obj(&[
        ("connectionType", name("SET_VARIABLE")),
        ("targetVariableID", guid(START)),
        ("targetVariableData", boolean(true)),
    ]);
    let (player, screen) = click_button(&doc(vec![not_a_variable], false));
    assert_eq!(screen.skipped(), 1);
    assert_eq!(player.screen(), common::id(START));
}

#[test]
fn every_number_comparison_plays_its_branch_only_when_it_holds() {
    // SHOW stores 2; each comparison is tried against 1, 2 and 3 in turn.
    let cases = [
        ("EQUALS", [false, true, false]),
        ("NOT_EQUAL", [true, false, true]),
        ("LESS_THAN", [false, false, true]),
        ("LESS_THAN_OR_EQUAL", [false, true, true]),
        ("GREATER_THAN", [true, false, false]),
        ("GREATER_THAN_OR_EQUAL", [true, true, false]),
    ];
    for (function, holds) in cases {
        for (operand, holds) in [1.0, 2.0, 3.0].into_iter().zip(holds) {
            let stored = stored_doc(
                vec![branch(compare_show(function, number(operand)))],
                "FLOAT",
                number(2.0),
            );
            let (player, screen) = click_button(&stored);
            assert_eq!(
                screen.skipped(),
                0,
                "{function} against {operand} is played"
            );
            let expected = if holds { YES } else { NO };
            assert_eq!(
                player.screen(),
                common::id(expected),
                "{function}: 2 against {operand}"
            );
        }
    }
}

/// "Navigate" to `to` playing its own `transition` over `duration` seconds.
fn navigate_with(to: u32, transition: &str, duration: f64) -> Val {
    obj(&[
        ("transitionNodeID", guid(to)),
        ("connectionType", name("INTERNAL_NODE")),
        ("navigationType", name("NAVIGATE")),
        ("transitionType", name(transition)),
        ("transitionDuration", Val::Float(duration)),
    ])
}

#[test]
fn a_click_plays_the_transition_of_the_navigation_it_runs_not_the_first_actions() {
    // The variable set before it plays no transition; the navigation after it plays its own.
    let (player, _) = click_button(&doc(
        vec![set_show(true), navigate_with(YES, "PUSH_FROM_RIGHT", 0.5)],
        false,
    ));
    assert_eq!(player.screen(), common::id(YES));
    let transition = player.transition(0.2).expect("the navigation animates");
    assert_eq!(transition.kind, "PUSH_FROM_RIGHT");
}

/// A stored comparison of `variable` with a boolean operand, by `function`, as a condition holds it.
fn compare(variable: u32, function: &str, operand: Val) -> Val {
    let alias = obj(&[("value", obj(&[("alias", obj(&[("guid", guid(variable))]))]))]);
    wrap(obj(&[
        ("expressionFunction", name(function)),
        ("expressionArguments", Val::Arr(vec![alias, operand])),
    ]))
}

/// `variable` is true.
fn is_true(variable: u32) -> Val {
    compare(variable, "EQUALS", boolean(true))
}

/// `function` (`AND`, `OR` or `NOT`) of stored conditions.
fn combine(function: &str, conditions: Vec<Val>) -> Val {
    wrap(obj(&[
        ("expressionFunction", name(function)),
        ("expressionArguments", Val::Arr(conditions)),
    ]))
}

/// The expression object of a stored condition: the node a condition's `value` holds.
fn wrap(expression: Val) -> Val {
    obj(&[
        ("value", obj(&[("expressionValue", expression)])),
        ("dataType", name("EXPRESSION")),
        ("resolvedDataType", name("BOOLEAN")),
    ])
}

/// `doc` with two boolean variables: SHOW stored as `show` and OTHER as `other`.
fn two_booleans_doc(actions: Vec<Val>, show: bool, other: bool) -> Document {
    let mut button = node(BUTTON, START, "RECTANGLE");
    button.data.set("prototypeInteractions", on_click(actions));
    let mut collection = node(SET, CANVAS, "VARIABLE_SET");
    collection.data.set(
        "variableSetModes",
        Val::Arr(vec![obj(&[
            ("id", guid(MODE)),
            ("name", Val::Str("Default".into())),
            ("sortPosition", Val::Str("a".into())),
        ])]),
    );
    let variable = |id: u32, value: bool| {
        let mut v = node(id, CANVAS, "VARIABLE");
        v.data.set("variableSetID", guid(SET));
        v.data.set("variableResolvedType", name("BOOLEAN"));
        v.data.set(
            "variableDataValues",
            obj(&[(
                "entries",
                Val::Arr(vec![obj(&[
                    ("modeID", guid(MODE)),
                    ("variableData", boolean(value)),
                ])]),
            )]),
        );
        v
    };
    document(vec![
        node(CANVAS, 0, "CANVAS"),
        node(START, CANVAS, "FRAME"),
        button,
        node(YES, CANVAS, "FRAME"),
        node(NO, CANVAS, "FRAME"),
        collection,
        variable(SHOW, show),
        variable(OTHER, other),
    ])
}

#[test]
fn and_or_not_and_a_nested_mix_play_their_truth_tables() {
    for show in [true, false] {
        for other in [true, false] {
            let checks = [
                (
                    "and",
                    combine("AND", vec![is_true(SHOW), is_true(OTHER)]),
                    show && other,
                ),
                (
                    "or",
                    combine("OR", vec![is_true(SHOW), is_true(OTHER)]),
                    show || other,
                ),
                ("not", combine("NOT", vec![is_true(SHOW)]), !show),
                (
                    "nested",
                    combine(
                        "OR",
                        vec![
                            combine("AND", vec![is_true(SHOW), is_true(OTHER)]),
                            combine("NOT", vec![is_true(SHOW)]),
                        ],
                    ),
                    (show && other) || !show,
                ),
            ];
            for (shape, condition, holds) in checks {
                let (player, screen) =
                    click_button(&two_booleans_doc(vec![branch(condition)], show, other));
                assert_eq!(screen.skipped(), 0, "{shape} is read");
                let expected = if holds { YES } else { NO };
                assert_eq!(
                    player.screen(),
                    common::id(expected),
                    "{shape} with show {show} and other {other}"
                );
            }
        }
    }
}

#[test]
fn a_condition_nests_four_levels_and_no_deeper() {
    // Four levels: not(not(not(show is true))) is "show is not true".
    let mut four = is_true(SHOW);
    for _ in 0..3 {
        four = combine("NOT", vec![four]);
    }
    let (player, screen) = click_button(&doc(vec![branch(four)], true));
    assert_eq!(screen.skipped(), 0, "four levels are played");
    assert_eq!(player.screen(), common::id(NO));

    let mut five = is_true(SHOW);
    for _ in 0..4 {
        five = combine("NOT", vec![five]);
    }
    let (player, screen) = click_button(&doc(vec![branch(five)], true));
    assert_eq!(screen.skipped(), 1, "five levels are counted");
    assert_eq!(player.screen(), common::id(START), "and not played");
}

#[test]
fn an_and_or_of_fewer_than_two_conditions_is_counted_not_played() {
    let (player, screen) = click_button(&doc(
        vec![branch(combine("AND", vec![is_true(SHOW)]))],
        true,
    ));
    assert_eq!(screen.skipped(), 1, "the unreadable conditional is counted");
    assert_eq!(player.screen(), common::id(START), "and not played");
}
