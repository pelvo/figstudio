//! Ordered list markers as Figma draws them: every list level counts on its own, a deeper level
//! restarts after a shallower line, and the level picks the numbering (1., a., i.).
//!
//! Observed in Figma on a list of "alpha", "beta" (level 2), "ga", "delta" (level 3), "eps"
//! (level 3), "zeta": 1. alpha / a. beta / 2. ga / i. delta / ii. eps / 3. zeta.

use figstudio_fig::edit::text_runs::list_markers;
use figstudio_fig::{Obj, Val, intern};

fn text_data(lines: &[(&str, f32)]) -> Val {
    let line = |(kind, level): &(&str, f32)| {
        Val::Obj(Obj::from([
            ("lineType", Val::Enum(intern(kind))),
            ("indentationLevel", Val::Float(f64::from(*level))),
        ]))
    };
    Val::Obj(Obj::from([(
        "lines",
        Val::Arr(lines.iter().map(line).collect()),
    )]))
}

fn markers(lines: &[(&str, f32)]) -> Vec<String> {
    list_markers(Some(&text_data(lines)), 16.0)
        .map(|(marker, _)| marker)
        .collect()
}

const O: &str = "ORDERED_LIST";

#[test]
fn nested_ordered_levels_count_on_their_own_and_use_letters_and_roman_numerals() {
    assert_eq!(
        markers(&[(O, 1.), (O, 2.), (O, 1.), (O, 3.), (O, 3.), (O, 1.)]),
        ["1.", "a.", "2.", "i.", "ii.", "3."]
    );
}

#[test]
fn a_deeper_level_restarts_after_a_shallower_line_and_a_plain_line_ends_the_list() {
    assert_eq!(
        markers(&[
            (O, 1.),
            (O, 2.),
            (O, 2.),
            (O, 1.),
            (O, 2.),
            ("PLAIN", 0.),
            (O, 1.)
        ]),
        ["1.", "a.", "b.", "2.", "a.", "", "1."]
    );
}

#[test]
fn a_bullet_between_ordered_lines_restarts_the_count() {
    // Figma: "1. one", "• dot", "1. two".
    assert_eq!(
        markers(&[(O, 1.), ("UNORDERED_LIST", 1.), (O, 1.)]),
        ["1.", "•", "1."]
    );
}

#[test]
fn level_two_letters_run_past_z_as_figma_draws_them() {
    // Figma: "a. item 01" ... "z. item 26", "aa. item 27".
    let lines: Vec<(&str, f32)> = std::iter::once((O, 1.))
        .chain((0..27).map(|_| (O, 2.)))
        .collect();
    let all = markers(&lines);
    assert_eq!(
        (all[1].as_str(), all[26].as_str(), all[27].as_str()),
        ("a.", "z.", "aa.")
    );
}
