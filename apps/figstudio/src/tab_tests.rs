//! Tile documents of Preview states: a state with a switched variable mode draws its own tiles.
use super::*;

#[test]
fn a_switched_variable_mode_draws_its_own_tiles() {
    let plain = prototype::State::default();
    let mut light = plain.clone();
    light.modes.insert(Guid(300, 1), Guid(301, 1));
    let mut dark = plain.clone();
    dark.modes.insert(Guid(300, 1), Guid(302, 1));

    assert_eq!(
        state_doc(7, &plain),
        7,
        "no state keeps the document's own tiles"
    );
    assert_ne!(
        state_doc(7, &light),
        7,
        "a switched mode is not the plain tiles"
    );
    assert_ne!(
        state_doc(7, &light),
        state_doc(7, &dark),
        "another mode is other tiles"
    );
    assert_eq!(
        state_doc(7, &light),
        state_doc(7, &light.clone()),
        "the same mode reuses them"
    );
}
