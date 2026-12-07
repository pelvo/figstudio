//! Shared helpers for `figstudio-render` integration suites that edit documents before rendering.
#![allow(
    dead_code,
    reason = "each integration suite uses a different subset of these helpers"
)]

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
use figstudio_fig::{Document, Guid};
use figstudio_render::kurbo::Affine;
use figstudio_render::{Renderer, Viewport};

pub fn empty_page_doc(name: &str) -> (Document, Guid, History) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    let mut doc = Document::open(path).unwrap();
    let mut history = History::new(30);
    let page = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: name.into(),
        }],
    )[0];
    (doc, page, history)
}

pub fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    let (report, _) = execute_edit_ops(doc, history, ops, None, None, false).unwrap();
    assert!(report.applied);
    report.created_ids
}

pub fn create_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    [x, y, width, height]: [f64; 4],
    fill_hex: Option<&str>,
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: None,
            x,
            y,
            width,
            height,
            corner_radius: 0.0,
            fill_hex: fill_hex.map(str::to_owned),
            count: None,
            star_inner_scale: None,
        }],
    )[0]
}

pub fn render_page(doc: &Document, page: Guid, w: u16, h: u16) -> figstudio_render::Frame {
    let mut renderer = Renderer::new();
    renderer.render(
        doc,
        page,
        &Viewport {
            width: w,
            height: h,
            transform: Affine::IDENTITY,
            background: None,
        },
    )
}

pub fn render_page_rgba(doc: &Document, page: Guid, w: u16, h: u16) -> Vec<u8> {
    render_page(doc, page, w, h)
        .pixmap
        .data_as_u8_slice()
        .to_vec()
}

pub fn pixel_at(px: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let i = (y * w + x) * 4;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}
