//! An image paint's Figma adjustments (`paintFilter`) change the pixels drawn. Figma's own
//! equations are not published, so these tests check direction and neutrality, not exact values.

use std::io::Cursor;
use std::path::PathBuf;

use figstudio_fig::{Document, Node, Obj, Val};
use figstudio_render::Renderer;

fn structure() -> Document {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    Document::open(&path).unwrap()
}

/// A PNG of `side` x `side` pixels of one opaque colour.
fn flat_png(side: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(side, side, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A document whose first node is filled with the flat `rgb` image.
fn flat_image_doc(rgb: [u8; 3]) -> Document {
    let mut doc = structure();
    let hash = format!("{:040x}", 7u32);
    doc.images.insert(hash.clone(), flat_png(16, rgb));
    let page = doc.pages[0];
    let target = doc.children(page)[0];
    let bytes: Vec<u8> = (0..hash.len() / 2)
        .map(|i| u8::from_str_radix(&hash[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let mut image = Obj::new();
    image.insert("hash", Val::Bytes(bytes));
    let mut paint = Obj::new();
    paint.insert("type", Val::Enum("IMAGE"));
    paint.insert("visible", Val::Bool(true));
    paint.insert("opacity", Val::Float(1.0));
    paint.insert("image", Val::Obj(image));
    paint.insert("imageScaleMode", Val::Enum("STRETCH"));
    let mut nodes = doc.nodes.clone();
    let node = nodes.iter_mut().find(|n| n.id == target).unwrap();
    node.data.set("fillPaints", Val::Arr(vec![Val::Obj(paint)]));
    *node = Node::from_data(node.data.clone()).unwrap();
    doc.set_nodes(nodes).unwrap();
    doc
}

/// Sets the `paintFilter` of the image fill made by [`flat_image_doc`].
fn set_filter(doc: &mut Document, values: &[(&'static str, f32)]) {
    let target = doc.children(doc.pages[0])[0];
    let mut nodes = doc.nodes.clone();
    let node = nodes.iter_mut().find(|n| n.id == target).unwrap();
    let Some(Val::Arr(paints)) = node.data.get_mut("fillPaints") else {
        panic!("expected paints")
    };
    let mut filter = Obj::new();
    for (key, value) in values {
        filter.insert(key, Val::Float(f64::from(*value)));
    }
    paints[0].set("paintFilter", Val::Obj(filter));
    doc.set_nodes(nodes).unwrap();
}

#[test]
fn an_exposure_adjustment_brightens_the_drawn_pixels() {
    let mut r = Renderer::new();
    r.system_fonts = false;
    let warm = [200u8, 100, 50];
    let mut doc = flat_image_doc(warm);
    let page = doc.pages[0];
    let plain = r.render_fit(&doc, page, 1.0, 0.0, None).unwrap();
    set_filter(&mut doc, &[("exposure", 0.5)]);
    let lit = r.render_fit(&doc, page, 1.0, 0.0, None).unwrap();
    let expect = [warm[0], warm[1], warm[2], 255];
    let mut seen = 0;
    for (before, after) in plain
        .pixmap
        .data_as_u8_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(lit.pixmap.data_as_u8_slice().as_chunks::<4>().0)
    {
        if *before == expect {
            seen += 1;
            assert!(
                after[0] > warm[0] && after[1] > warm[1] && after[2] > warm[2],
                "exposure must brighten every channel: {after:?}"
            );
        }
    }
    assert!(seen > 100, "the image covers only {seen} px");
}

#[test]
fn an_svg_of_an_adjusted_image_embeds_the_adjusted_pixels_not_the_file() {
    let mut doc = flat_image_doc([200, 100, 50]);
    let root = doc.children(doc.pages[0])[0];
    let export = |doc: &Document| {
        Renderer::new()
            .render_export_svg_complete(doc, root, 1.0, None, usize::MAX, |_| None)
            .unwrap()
            .markup
    };
    let plain = export(&doc);
    set_filter(&mut doc, &[("exposure", 0.5)]);
    let adjusted = export(&doc);
    assert!(plain.contains("data:"), "the plain image is embedded");
    assert_ne!(
        plain, adjusted,
        "an adjusted image must not export the original file"
    );
}
