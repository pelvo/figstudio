//! Pattern tile placement for CENTER and END alignment and hexagonal tiles.
//!
//! Rules measured in Figma on one configuration (122 x 103 rectangle, 20 x 20 source, scale 1,
//! spacing 0.25 on both axes): period = tile x (1 + spacing) = 25; START offset 0; CENTER offset
//! (shape - tile) / 2; END offset shape - tile; hexagonal rows shift by half a period on odd rows.
//! Every sample point below is worked out by hand from those rules, not from the renderer.
mod common;

use common::{document, id, node, obj, paint, size};
use figstudio_fig::{Document, Val};
use figstudio_render::{Frame, Renderer, Viewport, kurbo::Affine};

/// Pixel width of the render below; the shape sits at the page origin.
const W: usize = 130;

fn red_pattern(h_align: &str, v_align: &str, tile_type: &str) -> Val {
    let text = |v: &str| Val::Str(v.into());
    Val::Arr(vec![obj(&[
        ("type", text("PATTERN")),
        ("sourceNodeId", id(3).to_val()),
        ("scale", Val::Float(1.)),
        ("patternSpacing", size(0.25, 0.25)),
        ("patternTileType", text(tile_type)),
        ("horizontalAlignment", text(h_align)),
        ("verticalAlignment", text(v_align)),
    ])])
}

/// A 122 x 103 rectangle filled with the pattern, and a 20 x 20 red source.
fn placed(h_align: &str, v_align: &str, tile_type: &str) -> Document {
    let mut target = node(2, 1, "RECTANGLE");
    target.data.set("size", size(122., 103.));
    target
        .data
        .set("fillPaints", red_pattern(h_align, v_align, tile_type));
    let mut tile = node(3, 1, "RECTANGLE");
    tile.data.set("size", size(20., 20.));
    tile.data.set("fillPaints", paint(1., 0., 0.));
    document(vec![node(1, 0, "CANVAS"), target, tile])
}

fn render(doc: &Document) -> Frame {
    Renderer::new().render(
        doc,
        id(2),
        &Viewport {
            width: 130,
            height: 110,
            transform: Affine::IDENTITY,
            background: None,
        },
    )
}

fn rgba(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
    let px = frame.pixmap.data_as_u8_slice();
    let i = (y * W + x) * 4;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}

/// Each sample is (x, y, covered by a tile). Tile samples must be red, gap samples transparent.
fn assert_placement(name: &str, doc: &Document, samples: &[(usize, usize, bool)]) {
    let frame = render(doc);
    assert_eq!(frame.stats.unsupported_paints, 0, "{name}: unsupported");
    for &(x, y, tile) in samples {
        let got = rgba(&frame, x, y);
        if tile {
            assert_eq!(got, [255, 0, 0, 255], "{name}: tile at {x}, {y}");
        } else {
            assert_eq!(got[3], 0, "{name}: gap at {x}, {y} is {got:?}");
        }
    }
}

// Offset 0: tiles at [0, 20) + 25k on both axes, gap [20, 25).
#[test]
fn start_rectangular_places_tiles_at_the_origin() {
    assert_placement(
        "START rectangular",
        &placed("START", "START", "RECTANGULAR"),
        &[
            (10, 10, true),
            (22, 10, false),
            (10, 22, false),
            (35, 35, true),
            (22, 35, false),
            (60, 60, true),
            (60, 22, false),
            (110, 90, true),
        ],
    );
}

// Offset (122 - 20) / 2 = 51 gives x tiles at 1 + 25k; (103 - 20) / 2 = 41.5 gives
// y tiles at 16.5 + 25k, so y tiles cover [0, 11.5) and [16.5, 36.5) within the first period.
#[test]
fn center_rectangular_centres_the_first_tile() {
    assert_placement(
        "CENTER rectangular",
        &placed("CENTER", "CENTER", "RECTANGULAR"),
        &[
            (11, 20, true),
            (11, 5, true),
            (36, 45, true),
            (61, 70, true),
            (23, 20, false),
            (11, 14, false),
            (23, 14, false),
            (11, 39, false),
        ],
    );
}

// Offset 122 - 20 = 102 gives x tiles at 2 + 25k; offset 103 - 20 = 83 gives y tiles at 8 + 25k.
#[test]
fn end_rectangular_anchors_the_last_tile_to_the_edge() {
    assert_placement(
        "END rectangular",
        &placed("END", "END", "RECTANGULAR"),
        &[
            (12, 18, true),
            (37, 43, true),
            (62, 68, true),
            (23, 18, false),
            (12, 5, false),
            (23, 5, false),
            (12, 30, false),
        ],
    );
}

// Rows at 25k; odd rows shift x by 12.5 (and -12.5 is the same mod 25).
#[test]
fn horizontal_hexagonal_staggers_odd_rows_by_half_a_period() {
    assert_placement(
        "HORIZONTAL_HEXAGONAL START",
        &placed("START", "START", "HORIZONTAL_HEXAGONAL"),
        &[
            (10, 10, true),
            (22, 10, false),
            (10, 22, false),
            (5, 35, true),
            (20, 35, true),
            (30, 35, true),
            (10, 35, false),
            (10, 60, true),
            (22, 60, false),
        ],
    );
}

// Columns at 25k; odd columns shift y by 12.5.
#[test]
fn vertical_hexagonal_staggers_odd_columns_by_half_a_period() {
    assert_placement(
        "VERTICAL_HEXAGONAL START",
        &placed("START", "START", "VERTICAL_HEXAGONAL"),
        &[
            (10, 10, true),
            (10, 22, false),
            (35, 20, true),
            (35, 5, true),
            (35, 10, false),
            (22, 5, false),
            (60, 10, true),
            (60, 22, false),
            (10, 50, true),
        ],
    );
}

// The SVG pattern uses the same cell as the raster: the cell size, and the alignment offset in
// its transform. The export places the shape at (2, 2) (viewBox "2 2 122 103"), so the anchor
// tile sits at (2, 2) plus the raster offset: (2 + 51, 2 + 41.5) for CENTER, (2, 2) for START.
#[test]
fn svg_pattern_cells_follow_the_raster_placement() {
    for (name, h, v, tile, cell, transform) in [
        (
            "CENTER rectangular",
            "CENTER",
            "CENTER",
            "RECTANGULAR",
            r#"width="25" height="25""#,
            r#"patternTransform="matrix(1 0 0 1 53 43.5)""#,
        ),
        (
            "HORIZONTAL_HEXAGONAL START",
            "START",
            "START",
            "HORIZONTAL_HEXAGONAL",
            r#"width="25" height="50""#,
            r#"patternTransform="matrix(1 0 0 1 2 2)""#,
        ),
        (
            "VERTICAL_HEXAGONAL START",
            "START",
            "START",
            "VERTICAL_HEXAGONAL",
            r#"width="50" height="25""#,
            r#"patternTransform="matrix(1 0 0 1 2 2)""#,
        ),
    ] {
        let doc = placed(h, v, tile);
        let svg = Renderer::new()
            .render_export_svg_complete(&doc, id(2), 1., None, usize::MAX, |_| None)
            .unwrap();
        assert_eq!(svg.stats.unsupported_paints, 0, "{name}: unsupported");
        assert!(svg.markup.contains(cell), "{name}: {}", svg.markup);
        assert!(svg.markup.contains(transform), "{name}: {}", svg.markup);
    }
}

/// Hexagonal placement is confirmed only with START alignment, so other combinations are counted
/// and draw nothing.
#[test]
fn hexagonal_tiles_with_centre_or_end_alignment_draw_nothing_and_are_counted() {
    for (h, v) in [("CENTER", "CENTER"), ("END", "START"), ("START", "END")] {
        let frame = render(&placed(h, v, "HORIZONTAL_HEXAGONAL"));
        assert_eq!(frame.stats.unsupported_paints, 1, "{h}/{v}");
        let px = frame.pixmap.data_as_u8_slice();
        assert!(px.iter().all(|&b| b == 0), "{h}/{v} drew pixels");
    }
}
