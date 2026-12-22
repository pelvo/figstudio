//! Edit image pans a Crop image by changing its stored transform. The renderer must draw the
//! pixels at the new place: a pan moves what is drawn in the layer.

use std::io::Cursor;
use std::path::PathBuf;

use figstudio_fig::{Document, Node, Obj, Val};
use figstudio_render::Renderer;

fn structure() -> Document {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    Document::open(&path).unwrap()
}

/// A 16 × 16 PNG whose colour changes across both axes, so a shifted image is a different picture.
fn ramp_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(16, 16, |x, y| {
        image::Rgba([(x * 16) as u8, (y * 16) as u8, 128, 255])
    });
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// The first node of the page filled with the ramp image in Crop mode, its transform set to
/// `translate` (Figma's image-unit offset, which moves the picture by `-translate` layer widths).
fn crop_image_doc(translate: (f64, f64)) -> Document {
    let mut doc = structure();
    let hash = format!("{:040x}", 9u32);
    doc.images.insert(hash.clone(), ramp_png());
    let bytes: Vec<u8> = (0..hash.len() / 2)
        .map(|i| u8::from_str_radix(&hash[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let mut image = Obj::new();
    image.insert("hash", Val::Bytes(bytes));
    let mut matrix = Obj::new();
    for (key, value) in [
        ("m00", 1.0),
        ("m01", 0.0),
        ("m02", translate.0),
        ("m10", 0.0),
        ("m11", 1.0),
        ("m12", translate.1),
    ] {
        matrix.insert(key, Val::Float(value));
    }
    let mut paint = Obj::new();
    paint.insert("type", Val::Enum("IMAGE"));
    paint.insert("visible", Val::Bool(true));
    paint.insert("opacity", Val::Float(1.0));
    paint.insert("image", Val::Obj(image));
    paint.insert("imageScaleMode", Val::Enum("STRETCH"));
    paint.insert("transform", Val::Obj(matrix));
    let page = doc.pages[0];
    let target = doc.children(page)[0];
    let mut nodes = doc.nodes.clone();
    let node = nodes.iter_mut().find(|n| n.id == target).unwrap();
    node.data.set("fillPaints", Val::Arr(vec![Val::Obj(paint)]));
    *node = Node::from_data(node.data.clone()).unwrap();
    doc.set_nodes(nodes).unwrap();
    doc
}

#[test]
fn panning_a_crop_image_moves_the_drawn_pixels() {
    let mut r = Renderer::new();
    r.system_fonts = false;
    let page = structure().pages[0];
    let plain = r
        .render_fit(&crop_image_doc((0.0, 0.0)), page, 1.0, 0.0, None)
        .unwrap();
    // Pan the picture a quarter of the layer's width to the right.
    let panned = r
        .render_fit(&crop_image_doc((-0.25, 0.0)), page, 1.0, 0.0, None)
        .unwrap();
    let moved = plain
        .pixmap
        .data_as_u8_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(panned.pixmap.data_as_u8_slice().as_chunks::<4>().0)
        .filter(|(before, after)| before != after)
        .count();
    assert!(
        moved > 100,
        "a pan must change the drawn pixels, got {moved}"
    );
}
