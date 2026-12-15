//! Prototype flows, links and the player, on documents built in the test.
mod common;
#[path = "common/prototype.rs"]
mod proto;

use common::{document, id, instance, node, obj, paint, patch, size};
use figstudio_fig::{Document, Val};
use figstudio_render::Renderer;
use figstudio_render::Viewport;
use figstudio_render::kurbo::Affine;
use figstudio_render::kurbo::Point;
use figstudio_render::prototype::MAX_LINKS;
use figstudio_render::prototype::{self, Layer, Player, Screen, Step};
use proto::*;

fn read(doc: &Document, frame: figstudio_fig::Guid) -> Screen {
    Screen::read(&mut Renderer::new(), doc, frame)
}

#[test]
fn flows_name_their_start_frame() {
    let doc = prototype_doc();
    let flows = prototype::flows(&doc);
    assert_eq!(flows.len(), 1);
    assert_eq!((flows[0].name.as_str(), flows[0].start), ("Start", FIRST));
    assert_eq!(flows[0].page, doc.pages[0]);
    assert_eq!(prototype::start(&doc, doc.pages[0], None), Some(FIRST));
    assert_eq!(
        prototype::start(&doc, doc.pages[0], Some(BACK)),
        Some(SECOND),
        "a selection starts on its own screen"
    );
}

#[test]
fn a_click_on_a_link_navigates_and_back_returns() {
    let doc = prototype_doc();
    let first = read(&doc, FIRST);
    let link = &first.links[0];
    assert_eq!(first.links.len(), 1);
    assert_eq!(link.layer, Layer::Node(LINK));
    assert_eq!(link.step, Some(Step::Navigate(SECOND)));
    assert_eq!(first.hit(link.bounds.center()), Some(link));
    assert_eq!(first.hit(Point::new(-1e6, -1e6)), None);

    let second = read(&doc, SECOND);
    let back = second
        .links
        .iter()
        .find(|l| l.layer == Layer::Node(BACK))
        .unwrap();
    assert_eq!(back.step, Some(Step::Back));
    let hover = second
        .links
        .iter()
        .find(|l| l.layer == Layer::Node(HOVER))
        .unwrap();
    assert_eq!(
        (hover.trigger, hover.action, hover.step.clone()),
        ("ON_HOVER", "OVERLAY", None)
    );
    assert_eq!(
        second.skipped(),
        1,
        "the hover overlay is counted, not played"
    );

    let mut player = Player::new(FIRST);
    assert!(!player.go(Step::Back), "nowhere to go back to");
    assert!(player.go(Step::Navigate(SECOND)));
    assert_eq!(player.screen(), SECOND);
    assert!(player.go(Step::Back));
    assert_eq!(player.screen(), FIRST);
    player.go(Step::Navigate(SECOND));
    assert!(player.restart());
    assert_eq!(player.screen(), FIRST);
}

#[test]
fn reachable_follows_played_links_once() {
    let doc = prototype_doc();
    let (screens, truncated) = prototype::reachable(&mut Renderer::new(), &doc, &[FIRST], 10);
    let frames: Vec<_> = screens.iter().map(|s| s.frame).collect();
    assert_eq!((frames, truncated), (vec![FIRST, SECOND], false));
    let (screens, truncated) = prototype::reachable(&mut Renderer::new(), &doc, &[FIRST], 1);
    assert_eq!((screens.len(), truncated), (1, true));
}

#[test]
fn prototype_data_survives_a_save() {
    let doc = Document::from_bytes(&prototype_doc().to_bytes().unwrap()).unwrap();
    assert_eq!(prototype::flows(&doc), prototype::flows(&prototype_doc()));
    assert_eq!(read(&doc, FIRST), read(&prototype_doc(), FIRST));
}

/// Page 1 holds frame 4 with instance 5 of component 2 (child 3) and frames 10 and 11.
fn instance_doc(component: Val, child: Val, patches: Vec<Val>) -> Document {
    let mut symbol = node(2, 0, "SYMBOL");
    symbol.data.set("prototypeInteractions", component);
    let mut inner = node(3, 2, "RECTANGLE");
    inner.data.set("prototypeInteractions", child);
    document(vec![
        node(1, 0, "CANVAS"),
        symbol,
        inner,
        node(4, 1, "FRAME"),
        instance(5, 4, 2, patches),
        node(10, 1, "FRAME"),
        node(11, 1, "FRAME"),
    ])
}

#[test]
fn links_inside_instances_follow_the_component_and_its_overrides() {
    let doc = instance_doc(navigate(id(10)), navigate(id(10)), vec![]);
    let screen = read(&doc, id(4));
    let layers: Vec<_> = screen
        .links
        .iter()
        .map(|l| (l.layer.to_string(), l.step.clone()))
        .collect();
    assert_eq!(
        layers,
        vec![
            ("99:5".into(), Some(Step::Navigate(id(10)))),
            ("I99:5;99:3".into(), Some(Step::Navigate(id(10)))),
        ],
        "the instance uses its component's links, and its child's"
    );

    let overridden = instance_doc(
        Val::Arr(vec![]),
        navigate(id(10)),
        vec![patch(&[3], &[("prototypeInteractions", navigate(id(11)))])],
    );
    let screen = read(&overridden, id(4));
    assert_eq!(screen.links.len(), 1);
    assert_eq!(
        screen.links[0].step,
        Some(Step::Navigate(id(11))),
        "the override wins"
    );

    let hidden = instance_doc(
        Val::Arr(vec![]),
        navigate(id(10)),
        vec![patch(&[3], &[("visible", Val::Bool(false))])],
    );
    assert!(
        read(&hidden, id(4)).links.is_empty(),
        "hidden layers have no links"
    );
}

#[test]
fn links_to_missing_frames_are_listed_but_not_played() {
    let doc = instance_doc(navigate(id(777)), Val::Arr(vec![]), vec![]);
    let link = &read(&doc, id(4)).links[0];
    assert_eq!((link.destination, link.step.clone()), (Some(id(777)), None));
}

/// Writes the prototype to `$FIGSTUDIO_PROTOTYPE_FIXTURE` for `web/e2e/prototype.spec.mjs`.
#[test]
#[ignore = "writes a file for the browser spec"]
fn write_fixture() {
    let path = std::env::var("FIGSTUDIO_PROTOTYPE_FIXTURE").expect("FIGSTUDIO_PROTOTYPE_FIXTURE");
    prototype_doc().save(path).unwrap();
}

// Found by the adversarial review of PR #71; each failed before its fix.
#[test]
fn one_layer_past_the_link_cap_is_reported_truncated() {
    let mut link = node(3, 2, "RECTANGLE");
    let mut interactions = proto::navigate(id(4));
    let action = interactions.items()[0].get("actions").unwrap().items()[0].clone();
    let mut interaction = interactions.items()[0].clone();
    interaction.set("actions", Val::Arr(vec![action; MAX_LINKS + 1]));
    interactions = Val::Arr(vec![interaction]);
    link.data.set("prototypeInteractions", interactions);
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 1, "FRAME"),
        link,
        node(4, 1, "FRAME"),
    ]);
    let screen = Screen::read(&mut Renderer::new(), &doc, id(2));
    assert!(screen.truncated, "discarded links must be disclosed");
}

#[test]
fn a_rotated_link_is_hit_by_its_shape_not_its_box() {
    let mut frame = node(2, 1, "FRAME");
    frame.data.set("size", size(100.0, 100.0));
    let mut link = node(3, 2, "RECTANGLE");
    let c = std::f64::consts::FRAC_1_SQRT_2;
    link.data.set(
        "transform",
        obj(&[
            ("m00", Val::Float(c)),
            ("m01", Val::Float(-c)),
            ("m10", Val::Float(c)),
            ("m11", Val::Float(c)),
            ("m02", Val::Float(40.0)),
        ]),
    );
    link.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    link.data
        .set("prototypeInteractions", proto::navigate(id(4)));
    let doc = document(vec![node(1, 0, "CANVAS"), frame, link, node(4, 1, "FRAME")]);
    let mut renderer = Renderer::new();
    let screen = Screen::read(&mut renderer, &doc, id(2));
    let p = Point::new(13.0, 1.0);
    let render = renderer.render(
        &doc,
        id(2),
        &Viewport {
            width: 100,
            height: 100,
            transform: Affine::IDENTITY,
            background: None,
        },
    );
    let pixels = render.pixmap.data_as_u8_slice();
    let rgba = &pixels[(100 + 13) * 4..(100 + 14) * 4];
    assert_eq!(rgba[3], 0, "the renderer draws nothing at the point");
    assert!(
        screen.hit(p).is_none(),
        "a corner outside the rotated rectangle is not a link"
    );
}

#[test]
fn a_link_clipped_out_of_its_frame_cannot_be_clicked() {
    let mut frame = node(2, 1, "FRAME");
    frame.data.set("frameMaskDisabled", Val::Bool(false));
    let mut link = node(3, 2, "RECTANGLE");
    link.data
        .set("transform", obj(&[("m02", Val::Float(50.0))]));
    link.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    link.data
        .set("prototypeInteractions", proto::navigate(id(4)));
    let doc = document(vec![node(1, 0, "CANVAS"), frame, link, node(4, 1, "FRAME")]);
    let mut renderer = Renderer::new();
    let screen = Screen::read(&mut renderer, &doc, id(2));
    let p = Point::new(60.0, 10.0);
    let render = renderer.render(
        &doc,
        id(2),
        &Viewport {
            width: 100,
            height: 100,
            transform: Affine::IDENTITY,
            background: None,
        },
    );
    let pixels = render.pixmap.data_as_u8_slice();
    let rgba = &pixels[(10 * 100 + 60) * 4..(10 * 100 + 61) * 4];
    assert_eq!(rgba[3], 0, "the renderer draws nothing at the point");
    assert!(
        screen.hit(p).is_none(),
        "a fully clipped layer cannot be clicked"
    );
}

#[test]
fn a_click_plays_its_navigate_even_after_an_unplayed_action() {
    let mut link = node(3, 2, "RECTANGLE");
    let mut interaction = proto::navigate(id(4)).items()[0].clone();
    let navigate = interaction.get("actions").unwrap().items()[0].clone();
    let url = obj(&[
        ("connectionType", proto::name("URL")),
        ("connectionURL", Val::Str("https://example.invalid/".into())),
    ]);
    interaction.set("actions", Val::Arr(vec![navigate, url]));
    link.data
        .set("prototypeInteractions", Val::Arr(vec![interaction]));
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 1, "FRAME"),
        link,
        node(4, 1, "FRAME"),
    ]);
    let screen = Screen::read(&mut Renderer::new(), &doc, id(2));
    let hit = screen.hit(Point::new(20.0, 20.0));
    assert_eq!(
        hit.and_then(|l| l.step.clone()),
        Some(figstudio_render::prototype::Step::Navigate(id(4))),
        "the supported action of this click must still play"
    );
}

#[test]
fn a_link_to_a_hidden_frame_is_listed_but_not_played() {
    let mut doc = prototype_doc();
    let mut nodes = doc.nodes.clone();
    for n in &mut nodes {
        if n.id == SECOND {
            n.data.set("visible", Val::Bool(false));
        }
    }
    doc.set_nodes(nodes).unwrap();
    let first = read(&doc, FIRST);
    assert_eq!(
        (first.links[0].destination, first.links[0].step.clone()),
        (Some(SECOND), None)
    );
    let (screens, _) = prototype::reachable(&mut Renderer::new(), &doc, &[FIRST], 10);
    assert_eq!(screens.len(), 1, "a hidden frame is never shown");
}

/// A node of `kind` under `parent` with its top-left at (`x`, `y`).
fn placed(n: u32, parent: u32, kind: &str, x: f64, y: f64) -> figstudio_fig::Node {
    let mut node = node(n, parent, kind);
    node.data.set(
        "transform",
        obj(&[("m02", Val::Float(x)), ("m12", Val::Float(y))]),
    );
    node
}

#[test]
fn frames_follow_figmas_present_order() {
    let mut set = placed(7, 1, "FRAME", 0.0, 0.0);
    set.data.set("isStateGroup", Val::Bool(true));
    let mut hidden = placed(8, 1, "FRAME", 10.0, 10.0);
    hidden.data.set("visible", Val::Bool(false));
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        placed(2, 1, "FRAME", 500.0, 100.0),
        placed(3, 1, "FRAME", 0.0, 100.0),
        placed(4, 1, "SECTION", 0.0, 0.0),
        placed(5, 4, "FRAME", 200.0, -50.0),
        placed(6, 1, "SYMBOL", 0.0, -100.0),
        set,
        hidden,
        placed(9, 1, "INSTANCE", 0.0, -200.0),
    ]);
    assert_eq!(
        prototype::frames(&doc, id(1)),
        vec![id(5), id(3), id(2)],
        "frames in sections count; component sets, components, instances and hidden frames do not; rows top to bottom, then left to right"
    );
    assert_eq!(
        prototype::start(&doc, id(1), None),
        Some(id(5)),
        "no flow: the first frame"
    );
}

#[test]
fn frames_keep_figmas_insertion_sort_where_the_comparison_is_not_transitive() {
    // "Left first when they overlap vertically, else top first" is not transitive, so the
    // order depends on the sort: Figma's stable insertion sort from layer order gives this
    // one; starting from another order gives another.
    let sized = |n: u32, x: f64, y: f64, h: f64| {
        let mut f = placed(n, 1, "FRAME", x, y);
        f.data.set("size", size(40.0, h));
        f
    };
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        sized(10, 200.0, 40.0, 80.0),
        sized(11, 100.0, 100.0, 20.0),
        sized(12, 200.0, 40.0, 20.0),
        sized(13, 200.0, 0.0, 50.0),
    ]);
    assert_eq!(
        prototype::frames(&doc, id(1)),
        vec![id(13), id(11), id(10), id(12)]
    );
}

#[test]
fn present_is_black_where_the_page_sets_no_prototype_background() {
    let doc = prototype_doc();
    assert_eq!(
        prototype::background(&doc, doc.pages[0]).components,
        [0.0, 0.0, 0.0, 1.0]
    );
}

/// Variants 2 (red) and 4 (blue), each a 40×40 component with a 20×20 child of its colour,
/// and instance 6 of variant 2 on page 1. `extra` nodes are added.
fn variants(extra: Vec<figstudio_fig::Node>) -> Document {
    let variant = |n: u32, child: u32, (r, g, b): (f64, f64, f64)| {
        let mut v = node(n, 0, "SYMBOL");
        v.data.set("fillPaints", paint(r, g, b));
        let mut c = node(child, n, "RECTANGLE");
        c.data.set("size", size(20.0, 20.0));
        c.data.set("fillPaints", paint(r, g, b));
        c.data.set("overrideKey", id(50).to_val());
        vec![v, c]
    };
    let mut inst = instance(6, 1, 2, vec![]);
    inst.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    let mut nodes = vec![node(1, 0, "CANVAS"), inst];
    nodes.extend(variant(2, 3, (1.0, 0.0, 0.0)));
    nodes.extend(variant(4, 5, (0.0, 0.0, 1.0)));
    nodes.extend(extra);
    document(nodes)
}

fn render_with(
    doc: &Document,
    swaps: &[(Vec<figstudio_fig::Guid>, figstudio_fig::Guid)],
) -> Vec<u8> {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    renderer.prototype = std::sync::Arc::new(prototype::State {
        swaps: swaps.iter().cloned().collect(),
        ..Default::default()
    });
    renderer
        .render(
            doc,
            id(1),
            &figstudio_render::Viewport {
                width: 80,
                height: 80,
                transform: Affine::IDENTITY,
                background: None,
            },
        )
        .pixmap
        .data_as_u8_slice()
        .to_vec()
}

#[test]
fn a_swapped_instance_shows_the_other_variant_and_keeps_its_overrides() {
    let doc = variants(vec![]);
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    assert_eq!(common::pixel(&render_with(&doc, &[]), 30, 30), &red);
    let swapped = render_with(&doc, &[(vec![id(6)], id(4))]);
    assert_eq!(
        common::pixel(&swapped, 30, 30),
        &blue,
        "the variant's own fill"
    );
    assert_eq!(
        common::pixel(&swapped, 10, 10),
        &blue,
        "the variant's child"
    );

    let mut doc = variants(vec![]);
    let mut nodes = doc.nodes.clone();
    nodes
        .iter_mut()
        .find(|n| n.id == id(6))
        .unwrap()
        .data
        .set("fillPaints", paint(0.0, 1.0, 0.0));
    doc.set_nodes(nodes).unwrap();
    let swapped = render_with(&doc, &[(vec![id(6)], id(4))]);
    assert_eq!(
        common::pixel(&swapped, 30, 30),
        &[0, 255, 0, 255],
        "an overridden fill stays"
    );
    assert_eq!(common::pixel(&swapped, 10, 10), &blue);
}

#[test]
fn an_instance_inside_an_instance_is_swapped_by_its_path() {
    // Component 7 holds instance 8 of variant 2; instance 9 of component 7 sits at (40, 40).
    let mut holder = node(7, 0, "SYMBOL");
    holder.data.set("size", size(40.0, 40.0));
    let mut inner = instance(8, 7, 2, vec![]);
    inner.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    let mut outer = instance(9, 1, 7, vec![]);
    outer.data.set(
        "transform",
        obj(&[("m02", Val::Float(40.0)), ("m12", Val::Float(40.0))]),
    );
    let doc = variants(vec![holder, inner, outer]);
    let swapped = render_with(&doc, &[(vec![id(9), id(8)], id(4))]);
    assert_eq!(
        common::pixel(&swapped, 50, 50),
        &[0, 0, 255, 255],
        "inside instance 9"
    );
    assert_eq!(
        common::pixel(&swapped, 10, 10),
        &[255, 0, 0, 255],
        "instance 6 unchanged"
    );
}

fn swap_to(to: figstudio_fig::Guid) -> Vec<(&'static str, Val)> {
    vec![
        ("transitionNodeID", to.to_val()),
        ("connectionType", name("INTERNAL_NODE")),
        ("navigationType", name("SWAP_STATE")),
    ]
}

/// A button set 20 with variants 21 (default) and 22 (hover); screen 30 holds instance 31 of
/// the default at (0, 0). `default` and `hover` are the variants' interactions.
fn button(default: Val, hover: Val) -> Document {
    let mut set = placed(20, 1, "FRAME", 500.0, 0.0);
    set.data.set("isStateGroup", Val::Bool(true));
    let mut a = node(21, 20, "SYMBOL");
    a.data.set("prototypeInteractions", default);
    let mut b = placed(22, 20, "SYMBOL", 50.0, 0.0);
    b.data.set("prototypeInteractions", hover);
    let mut screen = node(30, 1, "FRAME");
    screen.data.set("size", size(100.0, 100.0));
    document(vec![
        node(1, 0, "CANVAS"),
        set,
        a,
        b,
        screen,
        instance(31, 30, 21, vec![]),
    ])
}

fn read_with(doc: &Document, player: &Player) -> Screen {
    let mut renderer = Renderer::new();
    renderer.prototype = std::sync::Arc::new(player.state().clone());
    Screen::read(&mut renderer, doc, id(30))
}

#[test]
fn while_hovering_swaps_the_variant_and_leaving_restores_it() {
    use prototype::Pointer;
    let doc = button(interaction("ON_HOVER", &swap_to(id(22))), Val::Arr(vec![]));
    let mut player = Player::new(id(30));
    let screen = read_with(&doc, &player);
    assert_eq!(
        screen.links[0].step,
        Some(Step::Swap {
            target: Layer::Node(id(31)),
            to: id(22)
        })
    );
    assert!(player.pointer(&screen, Pointer::Move(Point::new(10.0, 10.0)), 0.0));
    assert_eq!(
        player.state().swaps.get(&vec![id(31)]),
        Some(&id(22)),
        "hovered"
    );
    let screen = read_with(&doc, &player);
    assert!(
        screen.links.is_empty(),
        "the hover variant's own (no) links"
    );
    assert!(
        !player.pointer(&screen, Pointer::Move(Point::new(12.0, 12.0)), 0.05),
        "still over the button: the hover holds though the new variant has no hover link"
    );
    assert_eq!(player.state().swaps.get(&vec![id(31)]), Some(&id(22)));
    assert!(player.pointer(&screen, Pointer::Move(Point::new(90.0, 90.0)), 0.1));
    assert!(player.state().swaps.is_empty(), "left: back to the default");
}

#[test]
fn a_click_swaps_for_good_and_after_delay_fires_on_time() {
    use prototype::Pointer;
    let delayed = {
        let mut i = interaction("AFTER_TIMEOUT", &swap_to(id(21)));
        if let Val::Arr(items) = &mut i {
            items[0]
                .get_mut("event")
                .unwrap()
                .set("transitionTimeout", Val::Float(0.5));
        }
        i
    };
    let doc = button(interaction("ON_CLICK", &swap_to(id(22))), delayed);
    let mut player = Player::new(id(30));
    let screen = read_with(&doc, &player);
    let at = Point::new(10.0, 10.0);
    assert!(
        !player.pointer(&screen, Pointer::Down(at), 1.0),
        "a press alone does nothing"
    );
    assert!(
        player.pointer(&screen, Pointer::Up(at), 1.1),
        "a click swaps"
    );
    let screen = read_with(&doc, &player);
    assert_eq!(player.next_due(&screen), Some(1.6));
    assert!(!player.tick(&screen, 1.5), "not yet");
    assert!(
        player.tick(&screen, 1.6),
        "after 0.5 s the hover variant swaps back"
    );
    assert_eq!(player.state().swaps.get(&vec![id(31)]), Some(&id(21)));
}

#[test]
fn the_hover_fixture_button_has_a_played_swap() {
    let doc = hover_doc();
    let screen = read(&doc, FIRST);
    let button = screen.links.iter().find(|l| l.layer == Layer::Node(BUTTON));
    assert_eq!(
        button.map(|l| l.step.clone()),
        Some(Some(Step::Swap {
            target: Layer::Node(BUTTON),
            to: HOVERED
        })),
        "{:?}",
        screen
            .links
            .iter()
            .map(|l| (l.layer.to_string(), l.trigger))
            .collect::<Vec<_>>()
    );
}

#[test]
fn an_override_survives_a_swap_to_a_variant_whose_layers_have_other_keys() {
    // As Figma's variants: the same "Label" layer has another override key in each variant.
    let variant = |n: u32, child: u32, key: u32| {
        let mut v = node(n, 0, "SYMBOL");
        v.data.set("name", Val::Str(format!("State={n}")));
        let mut c = node(child, n, "RECTANGLE");
        c.data.set("name", Val::Str("Label".into()));
        c.data.set("size", size(20.0, 20.0));
        c.data.set("fillPaints", paint(1.0, 0.0, 0.0));
        c.data.set("overrideKey", id(key).to_val());
        vec![v, c]
    };
    let green = paint(0.0, 1.0, 0.0);
    let mut nodes = vec![
        node(1, 0, "CANVAS"),
        instance(6, 1, 2, vec![patch(&[50], &[("fillPaints", green)])]),
    ];
    nodes.extend(variant(2, 3, 50));
    nodes.extend(variant(4, 5, 51));
    let doc = document(nodes);
    assert_eq!(
        common::pixel(&render_with(&doc, &[]), 10, 10),
        &[0, 255, 0, 255]
    );
    assert_eq!(
        common::pixel(&render_with(&doc, &[(vec![id(6)], id(4))]), 10, 10),
        &[0, 255, 0, 255],
        "the instance's override of Label follows it into the other variant"
    );
}

#[test]
fn change_to_a_variant_of_another_copy_of_the_set_uses_the_same_named_variant() {
    // Set 40 is the original (its Hover variant 42); set 20 a republished copy whose
    // default variant 21 still links to 42. The button (an instance of 21) changes to the
    // copy's own Hover, 22, as in Figma.
    let named = |mut n: figstudio_fig::Node, name: &str| {
        n.data.set("name", Val::Str(name.into()));
        n.name = name.into();
        n
    };
    let hover_to_42 = interaction("ON_HOVER", &swap_to(id(42)));
    let mut set = placed(20, 1, "FRAME", 500.0, 0.0);
    set.data.set("isStateGroup", Val::Bool(true));
    let mut default = named(node(21, 20, "SYMBOL"), "Size=L, State=Default");
    default.data.set("prototypeInteractions", hover_to_42);
    let hover = named(placed(22, 20, "SYMBOL", 50.0, 0.0), "State=Hover, Size=L");
    let mut original = placed(40, 1, "FRAME", 900.0, 0.0);
    original.data.set("isStateGroup", Val::Bool(true));
    let original_hover = named(node(42, 40, "SYMBOL"), "Size=L, State=Hover");
    let mut screen = node(30, 1, "FRAME");
    screen.data.set("size", size(100.0, 100.0));
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        set,
        default,
        hover,
        original,
        original_hover,
        screen,
        instance(31, 30, 21, vec![]),
    ]);
    let links = Screen::read(&mut Renderer::new(), &doc, id(30)).links;
    assert_eq!(
        links[0].step,
        Some(Step::Swap {
            target: Layer::Node(id(31)),
            to: id(22)
        })
    );
}

#[test]
fn mouse_out_is_played_like_mouse_leave() {
    use prototype::Pointer;
    let doc = button(interaction("MOUSE_OUT", &swap_to(id(22))), Val::Arr(vec![]));
    let mut player = Player::new(id(30));
    let screen = read_with(&doc, &player);
    assert!(screen.links[0].step.is_some(), "MOUSE_OUT is played");
    player.pointer(&screen, Pointer::Move(Point::new(10.0, 10.0)), 0.0);
    assert!(player.pointer(&screen, Pointer::Move(Point::new(90.0, 90.0)), 0.1));
    assert_eq!(
        player.state().swaps.get(&vec![id(31)]),
        Some(&id(22)),
        "swapped on leaving"
    );
}

/// Screen 30 (80×80) holds scroller 32 (80×40, clips, scrolls down) whose content is a red
/// box 33 at y 100, a sticky header 34 at y 10 and a fixed badge 35 at y 0, x 60.
fn scroll_doc() -> Document {
    let mut screen = node(30, 1, "FRAME");
    screen.data.set("size", size(80.0, 80.0));
    let mut scroller = node(32, 30, "FRAME");
    scroller.data.set("size", size(80.0, 40.0));
    scroller.data.set("frameMaskDisabled", Val::Bool(false));
    scroller.data.set("scrollDirection", name("VERTICAL"));
    let mut boxed = placed(33, 32, "RECTANGLE", 0.0, 100.0);
    boxed.data.set("size", size(20.0, 20.0));
    boxed.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    let mut header = placed(34, 32, "RECTANGLE", 30.0, 10.0);
    header.data.set("size", size(20.0, 5.0));
    header.data.set("fillPaints", paint(0.0, 0.0, 1.0));
    header.data.set("scrollBehavior", name("STICKY_SCROLLS"));
    let mut badge = placed(35, 32, "RECTANGLE", 60.0, 0.0);
    badge.data.set("size", size(10.0, 10.0));
    badge.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    badge.data.set(
        "scrollBehavior",
        name("FIXED_WHEN_CHILD_OF_SCROLLING_FRAME"),
    );
    document(vec![
        node(1, 0, "CANVAS"),
        screen,
        scroller,
        boxed,
        header,
        badge,
    ])
}

fn render_state(doc: &Document, state: prototype::State) -> Vec<u8> {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    renderer.prototype = std::sync::Arc::new(state);
    renderer
        .render(
            doc,
            id(1),
            &figstudio_render::Viewport {
                width: 80,
                height: 80,
                transform: Affine::IDENTITY,
                background: None,
            },
        )
        .pixmap
        .data_as_u8_slice()
        .to_vec()
}

#[test]
fn a_scrolled_frame_moves_its_content_but_not_fixed_children_and_sticky_ones_stop() {
    let doc = scroll_doc();
    let at_top = render_state(&doc, prototype::State::default());
    assert_eq!(
        common::pixel(&at_top, 10, 30)[3],
        0,
        "the box is below the viewport"
    );
    let mut state = prototype::State::default();
    state.scrolls.insert(vec![id(32)], (0, 75));
    let scrolled = render_state(&doc, state);
    assert_eq!(
        common::pixel(&scrolled, 10, 30),
        &[255, 0, 0, 255],
        "the box scrolled in (y 25)"
    );
    assert_eq!(
        common::pixel(&scrolled, 64, 4),
        &[0, 255, 0, 255],
        "the fixed badge stays"
    );
    assert_eq!(
        common::pixel(&scrolled, 40, 2),
        &[0, 0, 255, 255],
        "the sticky header stops at the top"
    );
    assert_eq!(
        common::pixel(&scrolled, 10, 50)[3],
        0,
        "nothing drawn outside the viewport"
    );
}

#[test]
fn the_wheel_scrolls_the_frame_under_the_pointer_up_to_the_end_of_its_content() {
    use figstudio_render::kurbo::Vec2;
    use prototype::Pointer;
    let doc = scroll_doc();
    let screen = Screen::read(&mut Renderer::new(), &doc, id(30));
    assert_eq!(screen.scrollers.len(), 1);
    assert_eq!(
        screen.scrollers[0].max(),
        (0, 80),
        "content reaches y 120 in a 40-high frame"
    );
    let mut player = Player::new(id(30));
    assert!(
        !player.pointer(
            &screen,
            Pointer::Scroll(Point::new(10.0, 60.0), Vec2::new(0.0, 30.0)),
            0.0
        ),
        "outside the frame"
    );
    assert!(player.pointer(
        &screen,
        Pointer::Scroll(Point::new(10.0, 20.0), Vec2::new(0.0, 30.0)),
        0.0
    ));
    assert_eq!(player.state().scrolls.get(&vec![id(32)]), Some(&(0, 30)));
    player.pointer(
        &screen,
        Pointer::Scroll(Point::new(10.0, 20.0), Vec2::new(0.0, 500.0)),
        0.0,
    );
    assert_eq!(
        player.state().scrolls.get(&vec![id(32)]),
        Some(&(0, 80)),
        "stops at the end"
    );
    assert!(!player.pointer(
        &screen,
        Pointer::Scroll(Point::new(10.0, 20.0), Vec2::new(0.0, 10.0)),
        0.0
    ));
    player.pointer(
        &screen,
        Pointer::Scroll(Point::new(10.0, 20.0), Vec2::new(0.0, -500.0)),
        0.0,
    );
    assert!(player.state().scrolls.is_empty(), "back at the top");
}

#[test]
fn small_scroll_steps_add_up_and_are_taken_by_the_frame() {
    use figstudio_render::kurbo::Vec2;
    use prototype::Pointer;
    let doc = scroll_doc();
    let screen = Screen::read(&mut Renderer::new(), &doc, id(30));
    let mut player = Player::new(id(30));
    let at = Point::new(10.0, 20.0);
    let step = Vec2::new(0.0, 0.4);
    assert!(
        player.takes_scroll(&screen, at, step),
        "a frame that can move takes even a small step"
    );
    assert!(
        !player.pointer(&screen, Pointer::Scroll(at, step), 0.0),
        "0.4: not a whole unit yet"
    );
    player.pointer(&screen, Pointer::Scroll(at, step), 0.0);
    player.pointer(&screen, Pointer::Scroll(at, step), 0.0);
    assert_eq!(
        player.state().scrolls.get(&vec![id(32)]),
        Some(&(0, 1)),
        "1.2 units: one"
    );
}

fn render_pass(doc: &Document, pass: prototype::Pass, shift: (f64, f64)) -> Vec<u8> {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    renderer.prototype = std::sync::Arc::new(prototype::State {
        pass,
        ..Default::default()
    });
    renderer
        .render(
            doc,
            id(1),
            &figstudio_render::Viewport {
                width: 80,
                height: 80,
                transform: Affine::translate(shift),
                background: None,
            },
        )
        .pixmap
        .data_as_u8_slice()
        .to_vec()
}

/// `top` over `bottom` (premultiplied RGBA), only inside `clip` (x0, y0, x1, y1).
fn over(bottom: &mut [u8], top: &[u8], clip: (usize, usize, usize, usize)) {
    for y in clip.1..clip.3 {
        for x in clip.0..clip.2 {
            let i = (y * 80 + x) * 4;
            let a = u32::from(top[i + 3]);
            for c in 0..4 {
                bottom[i + c] =
                    (u32::from(top[i + c]) + u32::from(bottom[i + c]) * (255 - a) / 255) as u8;
            }
        }
    }
}

#[test]
fn base_plus_shifted_content_plus_pinned_layers_equals_the_full_scrolled_picture() {
    use prototype::{Pass, Pin};
    let doc = scroll_doc();
    let frame = vec![id(32)];
    let offset = (0.0, 75.0);
    let mut full_state = prototype::State::default();
    full_state.scrolls.insert(frame.clone(), (0, 75));
    let full = render_state(&doc, full_state);

    let scroller = Screen::read(&mut Renderer::new(), &doc, id(30))
        .scrollers
        .remove(0);
    assert_eq!(
        scroller.pinned,
        vec![(id(34), Pin::Sticky(30.0, 10.0)), (id(35), Pin::Fixed)]
    );
    let viewport = (0, 0, 80, 40);
    let mut picture = render_pass(&doc, Pass::Base(vec![frame.clone()]), (0.0, 0.0));
    let content = render_pass(&doc, Pass::Content(frame.clone()), (-offset.0, -offset.1));
    over(&mut picture, &content, viewport);
    for (child, pin) in &scroller.pinned {
        let layer = render_pass(&doc, Pass::Pinned(frame.clone(), *child), pin.shift(offset));
        over(&mut picture, &layer, viewport);
    }
    assert!(picture == full, "the layered picture is the full one");
    assert_ne!(
        render_pass(&doc, Pass::Base(vec![frame]), (0.0, 0.0)),
        full,
        "the base alone has no content"
    );
}

#[test]
fn retain_screens_prunes_history_dedups_consecutive_and_resets_dropped_active_screen() {
    use figstudio_render::kurbo::Vec2;
    use prototype::Pointer;

    let (a, b, c) = (id(101), id(102), id(103));
    let mut player = Player::new(a);
    assert!(player.go(Step::Navigate(b)));
    assert!(player.go(Step::Navigate(a)));
    assert!(player.go(Step::Navigate(c)));

    // Dropping `b` from `[a, b, a, c]` collapses `[a, a, c]` to `[a, c]`.
    assert!(player.retain_screens(|s| s != b));
    assert_eq!(player.screen(), c);
    assert!(player.can_go_back());
    assert!(player.go(Step::Back));
    assert_eq!(player.screen(), a);
    assert!(
        !player.can_go_back(),
        "consecutive duplicate entries created by pruning must be collapsed"
    );

    // Dropping an earlier screen keeps the active screen's scroll state; dropping the active
    // screen falls back to the surviving earlier screen, clears per-screen scroll/hover state,
    // and resets the delay clock.
    let doc = scroll_doc();
    let scroll_screen = Screen::read(&mut Renderer::new(), &doc, id(30));
    let delayed = {
        let mut i = interaction("AFTER_TIMEOUT", &swap_to(id(21)));
        if let Val::Arr(items) = &mut i {
            items[0]
                .get_mut("event")
                .unwrap()
                .set("transitionTimeout", Val::Float(0.5));
        }
        i
    };
    let delay_doc = button(delayed, Val::Arr(vec![]));
    let delay_screen = Screen::read(&mut Renderer::new(), &delay_doc, id(30));

    let mut player = Player::new(a);
    assert!(player.go(Step::Navigate(b)));
    assert!(player.go(Step::Navigate(id(30))));
    assert!(player.pointer(
        &scroll_screen,
        Pointer::Scroll(Point::new(10.0, 20.0), Vec2::new(0.0, 25.0)),
        2.0,
    ));
    assert_eq!(player.state().scrolls.get(&vec![id(32)]), Some(&(0, 25)));

    // Prune `a` while active screen `30` survives: scroll state stays intact.
    assert!(player.retain_screens(|s| s != a));
    assert_eq!(player.screen(), id(30));
    assert_eq!(player.state().scrolls.get(&vec![id(32)]), Some(&(0, 25)));
    assert_eq!(player.next_due(&delay_screen), Some(0.5));

    // Prune active screen `30` while `b` survives: falls back to `b`, clears scrolls, resets since.
    assert!(player.retain_screens(|s| s != id(30)));
    assert_eq!(player.screen(), b);
    assert!(!player.can_go_back());
    assert!(
        player.state().scrolls.is_empty(),
        "dropping the active screen must clear per-screen scroll offsets"
    );
    assert_eq!(
        player.next_due(&delay_screen),
        Some(2.5),
        "dropping the active screen must reset the delay clock to `now`"
    );

    // Pruning every remaining screen returns false while keeping `screen()` panic-free.
    assert!(!player.retain_screens(|_| false));
    assert_eq!(player.screen(), b);
}

/// [`prototype_doc`] with the first screen's link storing `transition`, `duration`, `easing`.
fn timed_doc(
    transition: &str,
    duration: Option<f64>,
    easing: Option<&str>,
    points: Option<[f64; 4]>,
) -> Document {
    let mut doc = prototype_doc();
    let mut nodes = doc.nodes.clone();
    let mut action = vec![
        ("transitionNodeID", SECOND.to_val()),
        ("connectionType", proto::name("INTERNAL_NODE")),
        ("navigationType", proto::name("NAVIGATE")),
        ("transitionType", proto::name(transition)),
    ];
    if let Some(d) = duration {
        action.push(("transitionDuration", Val::Float(d)));
    }
    if let Some(e) = easing {
        action.push(("easingType", proto::name(e)));
    }
    if let Some(p) = points {
        action.push(("easingFunction", Val::Arr(p.map(Val::Float).to_vec())));
    }
    for node in &mut nodes {
        if node.id == LINK {
            node.data.set(
                "prototypeInteractions",
                proto::interaction("ON_CLICK", &action),
            );
        }
    }
    doc.set_nodes(nodes).unwrap();
    doc
}

fn click_link(doc: &Document, player: &mut Player, now: f64) -> bool {
    use prototype::Pointer;
    let screen = read(doc, player.screen());
    let at = screen.links[0].bounds.center();
    player.pointer(&screen, Pointer::Down(at), now);
    player.pointer(&screen, Pointer::Up(at), now)
}

#[test]
fn easing_curves_start_at_0_end_at_1_and_lean_the_way_their_names_say() {
    for name in [
        "LINEAR",
        "IN_CUBIC",
        "OUT_CUBIC",
        "INOUT_CUBIC",
        "IN_BACK_CUBIC",
        "OUT_BACK_CUBIC",
        "INOUT_BACK_CUBIC",
        "GENTLE_SPRING",
    ] {
        assert!(
            prototype::ease(name, 0.0).abs() < 1e-9,
            "{name} starts at 0"
        );
        assert!(
            (prototype::ease(name, 1.0) - 1.0).abs() < 1e-9,
            "{name} ends at 1"
        );
    }
    assert!((prototype::ease("LINEAR", 0.25) - 0.25).abs() < 1e-12);
    assert!(prototype::ease("OUT_CUBIC", 0.5) > 0.6, "ease out is ahead");
    assert!(prototype::ease("IN_CUBIC", 0.5) < 0.4, "ease in is behind");
    assert!((prototype::ease("INOUT_CUBIC", 0.5) - 0.5).abs() < 1e-6);
    assert!(
        prototype::ease("OUT_BACK_CUBIC", 0.8) > 1.0,
        "a back curve overshoots"
    );
}

#[test]
fn a_played_link_runs_its_stored_transition_for_its_duration_with_its_easing() {
    let doc = timed_doc("DISSOLVE", Some(0.4), Some("LINEAR"), None);
    let mut player = Player::new(FIRST);
    assert!(click_link(&doc, &mut player, 10.0));
    assert_eq!(player.screen(), SECOND);
    let t = player.transition(10.2).expect("a dissolve is animated");
    assert_eq!((t.from, t.kind), (FIRST, "DISSOLVE"));
    assert!(
        (t.progress - 0.5).abs() < 1e-6,
        "linear halfway: {}",
        t.progress
    );
    assert_eq!(player.transition_end(), Some(10.4));
    assert!(player.transition(10.4).is_none(), "done after its duration");

    let doc = timed_doc("DISSOLVE", Some(0.4), Some("OUT_CUBIC"), None);
    let mut player = Player::new(FIRST);
    click_link(&doc, &mut player, 0.0);
    assert!(
        player.transition(0.2).unwrap().progress > 0.6,
        "ease out is ahead at half time"
    );
}

#[test]
fn a_custom_bezier_plays_its_stored_control_points() {
    // Handles (0.5, 0) and (0.5, 1): at s = 0.25 the curve is at (x, y) = (0.296875, 0.15625).
    let points = [0.5, 0.0, 0.5, 1.0];
    let doc = timed_doc("DISSOLVE", Some(1.0), Some("CUSTOM_CUBIC"), Some(points));
    let mut player = Player::new(FIRST);
    assert!(click_link(&doc, &mut player, 0.0));
    let at = player.transition(0.296_875).unwrap().progress;
    assert!((at - 0.15625).abs() < 1e-4, "bezier at x = 0.296875: {at}");
    let half = player.transition(0.5).unwrap().progress;
    assert!(
        (half - 0.5).abs() < 1e-6,
        "symmetric handles are 0.5 at half time: {half}"
    );

    // Control x outside 0..=1 is clamped and y may overshoot: the progress stays finite.
    let doc = timed_doc(
        "DISSOLVE",
        Some(1.0),
        Some("CUSTOM_CUBIC"),
        Some([-1.0, 2.0, 2.0, -1.0]),
    );
    let mut player = Player::new(FIRST);
    assert!(click_link(&doc, &mut player, 0.0));
    let clamped = player.transition(0.5).unwrap().progress;
    assert!(clamped.is_finite(), "clamped handles: {clamped}");
}

#[test]
fn a_bouncy_spring_overshoots_one_then_settles_at_one() {
    let at = |i: usize| prototype::ease("SPRING_PRESET_TWO", i as f64 / 1000.0);
    let peak = (0..=1000).map(at).fold(f64::MIN, f64::max);
    assert!(peak > 1.1, "BOUNCY passes 1 on its way: peak {peak}");
    assert!((at(1000) - 1.0).abs() < 1e-9, "ends at 1: {}", at(1000));
    for i in 800..=1000 {
        assert!((at(i) - 1.0).abs() < 0.01, "settled at {i}: {}", at(i));
    }
    // SLOW is critically damped in Figma's panel: it never passes 1.
    let slow_peak = (0..=1000)
        .map(|i| prototype::ease("SPRING_PRESET_THREE", i as f64 / 1000.0))
        .fold(f64::MIN, f64::max);
    assert!(
        slow_peak <= 1.0 + 1e-9,
        "SLOW does not overshoot: {slow_peak}"
    );
}

#[test]
fn an_unknown_easing_name_falls_back_to_ease_out_without_panicking() {
    for t in [0.0, 0.5, 1.0] {
        let fallback = prototype::ease("NOT_A_CURVE", t);
        assert!(fallback.is_finite(), "{fallback}");
        assert_eq!(fallback, prototype::ease("OUT_CUBIC", t));
    }
}

#[test]
fn instant_links_and_zero_durations_do_not_animate_and_a_missing_duration_is_300_ms() {
    for (transition, duration) in [("INSTANT_TRANSITION", Some(0.4)), ("DISSOLVE", Some(0.0))] {
        let doc = timed_doc(transition, duration, None, None);
        let mut player = Player::new(FIRST);
        assert!(click_link(&doc, &mut player, 1.0));
        assert!(
            player.transition(1.1).is_none(),
            "{transition} {duration:?}"
        );
    }
    let doc = timed_doc("PUSH", None, None, None);
    let link = &read(&doc, FIRST).links[0];
    assert_eq!((link.duration, link.easing), (0.3, "OUT_CUBIC"));
    let mut player = Player::new(FIRST);
    click_link(&doc, &mut player, 2.0);
    assert!(player.transition(2.29).is_some());
    assert!(player.transition(2.31).is_none());
    // Going on by another route (restart) drops what was running.
    assert!(player.restart());
    assert!(player.transition(2.1).is_none());
}

#[test]
fn transitions_place_both_screens_as_figma_names_them() {
    let at = |kind: &'static str, progress: f64| {
        prototype::Transition {
            from: FIRST,
            kind,
            progress,
        }
        .placement()
    };
    let fade = at("DISSOLVE", 0.25);
    assert_eq!(
        (fade.old.alpha, fade.new.alpha, fade.new.dx),
        (1.0, 0.25, 0.0)
    );
    assert_eq!(
        at("SMART_ANIMATE", 0.5).new.alpha,
        0.5,
        "plays as a cross-fade"
    );

    let move_in = at("MOVE_FROM_RIGHT", 0.25);
    assert_eq!((move_in.new.dx, move_in.new.dy), (0.75, 0.0));
    assert_eq!((move_in.old.dx, move_in.old_on_top), (0.0, false));
    assert_eq!(
        at("SLIDE_FROM_TOP", 0.0).new.dy,
        -1.0,
        "starts a screen above"
    );
    assert_eq!(at("MOVE_FROM_BOTTOM", 1.0).new.dy, 0.0, "ends in place");

    let push = at("PUSH_FROM_LEFT", 0.25);
    assert_eq!(
        (push.new.dx, push.old.dx),
        (-0.75, 0.25),
        "pushed out the other side"
    );

    // Figma shows MOVE_OUT_TO_LEFT as "Move out" with the direction right: the old screen
    // moves off to the right over the new one, which stays put.
    let out = at("MOVE_OUT_TO_LEFT", 0.5);
    assert_eq!((out.old.dx, out.new.dx, out.old_on_top), (0.5, 0.0, true));
    assert_eq!(
        (out.old.dim, out.new.dim),
        (0.0, 0.0),
        "a move darkens nothing"
    );

    // Measured in Figma's presentation: a slide also moves the screen underneath a quarter of
    // the way, the same way, and darkens it by up to half.
    let slide_in = at("SLIDE_FROM_RIGHT", 0.5);
    assert_eq!((slide_in.new.dx, slide_in.new.dim), (0.5, 0.0));
    assert_eq!(
        (slide_in.old.dx, slide_in.old.dim, slide_in.old_on_top),
        (-0.125, 0.25, false),
        "the old screen drifts left and darkens"
    );
    assert_eq!(
        at("SLIDE_FROM_TOP", 1.0).old.dy,
        0.25,
        "ends a quarter down"
    );
    let slide_out = at("SLIDE_OUT_TO_RIGHT", 0.5);
    assert_eq!((slide_out.old.dx, slide_out.old.dim), (-0.5, 0.0));
    assert_eq!(
        (slide_out.new.dx, slide_out.new.dim, slide_out.old_on_top),
        (0.125, 0.25, true),
        "the new screen comes the last quarter in from the right and lightens"
    );
    let start = at("SLIDE_OUT_TO_RIGHT", 0.0).new;
    assert_eq!((start.dx, start.dim), (0.25, 0.5));
}

#[test]
fn an_overlay_link_opens_the_frame_over_the_screen_and_a_close_link_closes_it() {
    use prototype::Pointer;
    let doc = overlay_doc("BOTTOM_RIGHT", false);
    let mut player = Player::new(FIRST);
    assert!(click_link(&doc, &mut player, 1.0));
    assert_eq!(player.screen(), FIRST, "the screen stays");
    assert_eq!(player.overlay(), Some(SECOND));
    click_link(&doc, &mut player, 1.5);
    assert_eq!(player.overlay(), Some(SECOND), "opened once");

    // Placed at the screen's bottom right corner.
    let offset = prototype::overlay_offset(&doc, FIRST, SECOND, SECOND, None).unwrap();
    let screen = read(&doc, SECOND).moved(offset);
    let base = figstudio_render::node_bounds(&doc, FIRST).unwrap();
    assert!((screen.bounds.x1 - base.x1).abs() < 1e-6 && (screen.bounds.y1 - base.y1).abs() < 1e-6);

    // A click on the overlay's close link, at its placed position, closes it.
    let close = screen
        .links
        .iter()
        .find(|l| l.layer == Layer::Node(BACK))
        .unwrap();
    assert_eq!(close.step, Some(Step::Close));
    let at = close.bounds.center();
    player.pointer(&screen, Pointer::Down(at), 2.0);
    assert!(player.pointer(&screen, Pointer::Up(at), 2.0));
    assert_eq!(player.overlay(), None);
    assert!(!player.go(Step::Close), "nothing left to close");
}

#[test]
fn a_click_outside_an_overlay_closes_it_only_when_its_settings_say_so() {
    use prototype::Pointer;
    for (close, stays) in [(true, false), (false, true)] {
        let doc = overlay_doc("TOP_LEFT", close);
        let mut player = Player::new(FIRST);
        assert!(click_link(&doc, &mut player, 1.0));
        let offset = prototype::overlay_offset(&doc, FIRST, SECOND, SECOND, None).unwrap();
        let screen = read(&doc, SECOND).moved(offset);
        assert_eq!(screen.close_outside, close);
        let outside = Point::new(screen.bounds.x1 + 50.0, screen.bounds.y1 + 50.0);
        player.pointer(&screen, Pointer::Down(outside), 2.0);
        let changed = player.pointer(&screen, Pointer::Up(outside), 2.0);
        assert_eq!(
            (changed, player.overlay().is_some()),
            (!stays, stays),
            "close on click outside = {close}"
        );
    }
}

#[test]
fn back_closes_an_overlay_before_it_leaves_the_screen_and_a_new_screen_closes_overlays() {
    let doc = overlay_doc("CENTER", false);
    let mut player = Player::new(FIRST);
    assert!(player.go(Step::Overlay {
        to: SECOND,
        at: None
    }));
    assert!(
        !player.go(Step::Overlay {
            to: SECOND,
            at: None
        }),
        "already open"
    );
    assert!(player.go(Step::Back), "Back closes the overlay");
    assert_eq!((player.screen(), player.overlay()), (FIRST, None));

    player.go(Step::Overlay {
        to: SECOND,
        at: None,
    });
    assert!(player.go(Step::Navigate(SECOND)));
    assert_eq!(
        player.overlay(),
        None,
        "a new screen starts without overlays"
    );
    let centre = prototype::overlay_offset(&doc, FIRST, SECOND, SECOND, None).unwrap();
    let (base, own) = (
        figstudio_render::node_bounds(&doc, FIRST).unwrap(),
        figstudio_render::node_bounds(&doc, SECOND).unwrap(),
    );
    assert!(
        ((own + centre).center().x - base.center().x).abs() < 1e-6,
        "centred by default"
    );
}

#[test]
fn a_manual_overlay_opens_at_the_trigger_plus_the_links_stored_offset() {
    // Checked by playing the same shape of file in Figma: the overlay's top left was the
    // trigger layer's top left plus `overlayRelativePosition` stored on the link.
    let doc = overlay_doc_at("MANUAL", false, Some((10.0, 6.0)));
    let first = read(&doc, FIRST);
    let link = &first.links[0];
    let Some(Step::Overlay { to, at }) = link.step.clone() else {
        panic!("not an overlay link: {:?}", link.step);
    };
    assert_eq!(to, SECOND);
    let at = at.expect("a manual offset is read from the link");
    assert_eq!(
        (at.x, at.y),
        (link.bounds.x0 + 10.0, link.bounds.y0 + 6.0),
        "from the trigger's top left"
    );
    let offset = prototype::overlay_offset(&doc, FIRST, SECOND, SECOND, Some(at)).unwrap();
    let own = figstudio_render::node_bounds(&doc, SECOND).unwrap();
    assert!(((own.x0 + offset.x) - at.x).abs() < 1e-6 && ((own.y0 + offset.y) - at.y).abs() < 1e-6);
    // Without a stored offset a manual overlay centres.
    let plain = overlay_doc_at("MANUAL", false, None);
    let Some(Step::Overlay { at: None, .. }) = read(&plain, FIRST).links[0].step.clone() else {
        panic!("no offset expected");
    };
}

#[test]
fn an_overlays_background_dim_is_read_as_figma_stores_it() {
    assert_eq!(
        prototype::overlay_dim(&overlay_doc("CENTER", false), SECOND),
        None
    );
    assert_eq!(
        prototype::overlay_dim(&with_dim(overlay_doc("CENTER", false)), SECOND),
        Some([0.0, 0.0, 0.0, 0.25])
    );
}

#[test]
fn swap_overlay_replaces_the_open_overlay_or_goes_to_the_frame_when_none_is_open() {
    // Figma's "Swap overlay" (`SWAP`); with no overlay open it showed the destination frame
    // as a screen when played in Figma.
    let mut doc = overlay_doc("CENTER", false);
    let mut nodes = doc.nodes.clone();
    for node in &mut nodes {
        if node.id == LINK {
            node.data.set(
                "prototypeInteractions",
                proto::interaction(
                    "ON_CLICK",
                    &[
                        ("transitionNodeID", SECOND.to_val()),
                        ("connectionType", proto::name("INTERNAL_NODE")),
                        ("navigationType", proto::name("SWAP")),
                    ],
                ),
            );
        }
    }
    doc.set_nodes(nodes).unwrap();
    assert_eq!(
        read(&doc, FIRST).links[0].step,
        Some(Step::SwapOverlay {
            to: SECOND,
            at: None
        })
    );

    let mut none_open = Player::new(FIRST);
    assert!(click_link(&doc, &mut none_open, 1.0));
    assert_eq!((none_open.screen(), none_open.overlay()), (SECOND, None));

    let other = figstudio_fig::Guid(1, 99);
    let mut open = Player::new(FIRST);
    assert!(open.go(Step::Overlay {
        to: other,
        at: None
    }));
    assert!(click_link(&doc, &mut open, 2.0));
    assert_eq!((open.screen(), open.overlay()), (FIRST, Some(SECOND)));
    assert_eq!(open.overlays().count(), 1, "replaced, not stacked");
    assert!(
        !open.go(Step::SwapOverlay {
            to: SECOND,
            at: None
        }),
        "swapping to the overlay already shown changes nothing"
    );
}

#[test]
fn an_overlay_plays_its_transition_in_and_the_same_one_mirrored_when_it_closes() {
    use prototype::Pointer;
    let doc = animated_overlay_doc("MOVE_FROM_BOTTOM", 1.0);
    let mut player = Player::new(FIRST);
    assert!(click_link(&doc, &mut player, 10.0));
    let progress = |p: &Player, now: f64| {
        let v = p.overlay_views(now);
        (v.len(), v.first().map(|o| (o.kind, o.progress, o.open)))
    };
    assert_eq!(
        progress(&player, 10.0),
        (1, Some(("MOVE_FROM_BOTTOM", 0.0, true)))
    );
    assert_eq!(progress(&player, 10.25).1.map(|o| o.1), Some(0.25));
    assert_eq!(
        progress(&player, 11.5).1.map(|o| o.1),
        Some(1.0),
        "in place once done"
    );
    assert_eq!(player.motion_end(10.5), Some(11.0));
    assert_eq!(player.motion_end(11.5), None);

    // A click outside closes it; it keeps drawing, going back out, and takes no pointer.
    let offset = prototype::overlay_offset(&doc, FIRST, SECOND, SECOND, None).unwrap();
    let screen = read(&doc, SECOND).moved(offset);
    let outside = Point::new(screen.bounds.x1 + 50.0, screen.bounds.y1 + 50.0);
    player.pointer(&screen, Pointer::Down(outside), 20.0);
    assert!(player.pointer(&screen, Pointer::Up(outside), 20.0));
    assert_eq!(player.overlay(), None, "no longer takes the pointer");
    assert_eq!(
        progress(&player, 20.25),
        (1, Some(("MOVE_FROM_BOTTOM", 0.75, false)))
    );
    assert_eq!(progress(&player, 20.75).1.map(|o| o.1), Some(0.25));
    assert_eq!(progress(&player, 21.5).0, 0, "gone when its time is up");
    assert_eq!(player.motion_end(20.5), Some(21.0));

    // Instant overlays, and screen changes, leave nothing behind.
    let doc = animated_overlay_doc("INSTANT_TRANSITION", 1.0);
    let mut instant = Player::new(FIRST);
    click_link(&doc, &mut instant, 1.0);
    assert!(instant.go(Step::Close));
    assert_eq!(instant.overlay_views(1.1).len(), 0);
    let doc = animated_overlay_doc("DISSOLVE", 1.0);
    let mut leaving = Player::new(FIRST);
    click_link(&doc, &mut leaving, 1.0);
    leaving.go(Step::Close);
    assert_eq!(leaving.overlay_views(1.1).len(), 1);
    leaving.go(Step::Navigate(SECOND));
    assert_eq!(
        leaving.overlay_views(1.1).len(),
        0,
        "a new screen ends them"
    );
}

#[test]
fn overlay_poses_follow_figma_dissolve_in_place_and_slide_from_the_screen_edge() {
    use figstudio_render::kurbo::Rect;
    let screen = Rect::new(0.0, 0.0, 400.0, 300.0);
    let placed = Rect::new(120.0, 100.0, 280.0, 200.0); // 160 x 100, centred
    let pose = |kind: &str, p: f64| prototype::overlay_pose(kind, p, screen, placed);

    let fade = pose("DISSOLVE", 0.25);
    assert_eq!((fade.alpha, fade.shift.x, fade.shift.y), (0.25, 0.0, 0.0));
    assert_eq!(pose("SMART_ANIMATE", 0.5).alpha, 0.5, "plays as a dissolve");
    assert_eq!(pose("DISSOLVE", 1.3).alpha, 1.0, "never past opaque");

    // From the bottom: starts with its top on the screen's bottom edge.
    assert_eq!(pose("MOVE_FROM_BOTTOM", 0.0).shift.y, 300.0 - 100.0);
    assert_eq!(pose("MOVE_FROM_BOTTOM", 0.5).shift.y, 100.0);
    assert_eq!(pose("MOVE_FROM_BOTTOM", 1.0).shift.y, 0.0);
    assert_eq!(pose("MOVE_FROM_BOTTOM", 0.5).alpha, 1.0);
    // From the top and the sides: starts with the facing edge on the screen's edge.
    assert_eq!(pose("MOVE_FROM_TOP", 0.0).shift.y, -200.0);
    assert_eq!(pose("SLIDE_FROM_LEFT", 0.0).shift.x, -280.0);
    assert_eq!(pose("MOVE_FROM_RIGHT", 0.0).shift.x, 400.0 - 120.0);
}

#[test]
fn a_closing_overlay_mirrors_its_opening_curve_as_figma_plays_it() {
    // Figma closes an eased overlay with the opening curve played forward and mirrored: an ease
    // out overlay closes at 1 - ease_out(t), not with the curve reversed in time (checked by
    // playing a file in Figma with a 6 s ease out transition).
    let doc = proto::animated_overlay_doc_easing("MOVE_FROM_BOTTOM", 1.0, "OUT_CUBIC");
    let mut player = Player::new(FIRST);
    assert!(click_link(&doc, &mut player, 10.0));
    player.tick(&read(&doc, FIRST), 20.0);
    assert!(player.go(Step::Close));
    let progress = player.overlay_views(20.25)[0].progress;
    let mirrored = 1.0 - prototype::ease("OUT_CUBIC", 0.25);
    assert!(
        (progress - mirrored).abs() < 1e-9,
        "closing at 0.25 s: {progress}, expected {mirrored}"
    );
}

#[test]
fn a_swapped_in_overlay_is_placed_as_the_overlay_it_replaces() {
    // Checked by playing files in Figma: a swap overlay opens where the overlay it replaces
    // stands, by that overlay's position setting, whatever the new one stores.
    // A smaller overlay than the screen (both frames are 500 wide), so centred and bottom right differ.
    let mut doc = overlay_doc("BOTTOM_RIGHT", false);
    let mut nodes = doc.nodes.clone();
    for node in &mut nodes {
        if node.id == SECOND {
            node.data.set(
                "size",
                fields(&[("x", Val::Float(200.0)), ("y", Val::Float(100.0))]),
            );
        }
    }
    doc.set_nodes(nodes).unwrap();
    let mut player = Player::new(FIRST);
    assert!(player.go(Step::Overlay {
        to: SECOND,
        at: None
    }));
    let other = figstudio_fig::Guid(1, 99);
    assert!(player.go(Step::SwapOverlay {
        to: other,
        at: None
    }));
    let view = player.overlay_views(0.0)[0];
    assert_eq!(
        (view.frame, view.style),
        (other, SECOND),
        "placed as SECOND"
    );
    // The placement itself: SECOND's bottom right setting puts an overlay at the screen's
    // bottom right, FIRST has none (centred).
    let base = figstudio_render::node_bounds(&doc, FIRST).unwrap();
    let offset = prototype::overlay_offset(&doc, FIRST, SECOND, SECOND, None).unwrap();
    let own = figstudio_render::node_bounds(&doc, SECOND).unwrap();
    assert!(((own + offset).x1 - base.x1).abs() < 1e-6, "bottom right");
    assert!(((own + offset).y1 - base.y1).abs() < 1e-6, "bottom right");
    let centred = prototype::overlay_offset(&doc, FIRST, SECOND, FIRST, None).unwrap();
    assert_ne!(offset, centred, "the style decides the placement");
}
