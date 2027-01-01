//! Controls for a pattern paint. Placement is stored even where rendering is still unsupported.
use egui::Ui;
use figstudio_fig::edit::{PaintPatch, PatternAlignment, PatternTileType};
use figstudio_fig::{Document, Guid, Node, Val};
use std::sync::Arc;

use super::design_component::pick;
use super::widgets::num_field;
use crate::tab::Tab;

#[derive(Clone)]
struct SourceCache {
    lineage: u64,
    revision: u64,
    targets: Vec<Guid>,
    options: Arc<Vec<(Guid, String)>>,
}

fn source_is_drawable(doc: &Document, node: &Node) -> bool {
    if node.data.get("styleType").is_some()
        || !(figstudio_render::geom::is_container(&node.kind)
            || matches!(
                node.kind.as_str(),
                "GROUP"
                    | "RECTANGLE"
                    | "ROUNDED_RECTANGLE"
                    | "ELLIPSE"
                    | "TEXT"
                    | "VECTOR"
                    | "LINE"
                    | "STAR"
                    | "REGULAR_POLYGON"
                    | "BOOLEAN_OPERATION"
                    | "CONNECTOR"
            ))
    {
        return false;
    }
    let Some(page) = doc.page_of(node.id) else {
        return false;
    };
    if doc.internal_pages.contains(&page) || !doc.pages.contains(&page) {
        return false;
    }
    let mut current = Some(node.id);
    while let Some(id) = current {
        if id == page {
            break;
        }
        let Some(layer) = doc.node(id) else {
            return false;
        };
        if layer.data.flag("isSlotContent") == Some(true) {
            return false;
        }
        current = layer.parent;
    }
    true
}

fn source_options(ui: &Ui, tab: &Tab, targets: &[Guid]) -> Arc<Vec<(Guid, String)>> {
    let key = ui.id().with("pattern_source_options");
    let cached = ui.ctx().data(|data| data.get_temp::<SourceCache>(key));
    if let Some(cache) = cached
        && cache.lineage == tab.doc.lineage
        && cache.revision == tab.doc.revision
        && cache.targets == targets
    {
        return cache.options;
    }
    let mut options: Vec<_> = tab
        .doc
        .nodes
        .iter()
        .filter(|n| !targets.contains(&n.id) && source_is_drawable(&tab.doc, n))
        .map(|n| (n.id, n.name.clone()))
        .collect();
    options.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    let options = Arc::new(options);
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            key,
            SourceCache {
                lineage: tab.doc.lineage,
                revision: tab.doc.revision,
                targets: targets.to_vec(),
                options: options.clone(),
            },
        )
    });
    options
}

pub(super) fn editor(
    ui: &mut Ui,
    tab: &Tab,
    targets: &[Guid],
    label: &str,
    paint: &Val,
    existing: bool,
) -> Option<(Option<Guid>, PaintPatch, String)> {
    let options = source_options(ui, tab, targets);
    let current = paint.get("sourceNodeId").and_then(Val::as_guid);
    let shown = current
        .and_then(|id| tab.doc.node(id))
        .map_or("None", |node| node.name.as_str());
    if let Some(source) = crate::kit::select(
        ui,
        &format!("{label} pattern source"),
        shown,
        current.as_ref(),
        &options,
        None,
    ) {
        return Some((
            Some(source),
            PaintPatch {
                source: Some(source),
                ..Default::default()
            },
            format!("design:{label}:pattern-source"),
        ));
    }
    if !existing {
        return None;
    }
    let scale = f64::from(paint.num("scale").unwrap_or(1.));
    if let Some(v) = num_field(
        ui,
        "%",
        &format!("{label} pattern scale"),
        Some(scale * 100.),
        1.,
        ui.available_width(),
    ) {
        return Some((
            None,
            PaintPatch {
                tile_scale: Some(v / 100.),
                ..Default::default()
            },
            format!("design:{label}:pattern-scale"),
        ));
    }
    for (axis, field) in [("x", "spacing_x"), ("y", "spacing_y")] {
        let value = paint
            .get("patternSpacing")
            .and_then(|v| v.num(axis))
            .or_else(|| paint.num("spacing"))
            .unwrap_or(0.);
        if let Some(v) = num_field(
            ui,
            "%",
            &format!("{label} pattern spacing {axis}"),
            Some(f64::from(value) * 100.),
            1.,
            ui.available_width(),
        ) {
            let mut patch = PaintPatch::default();
            if field == "spacing_x" {
                patch.spacing_x = Some(v / 100.);
            } else {
                patch.spacing_y = Some(v / 100.);
            }
            return Some((None, patch, format!("design:{label}:pattern-{field}")));
        }
    }
    let types = [
        (PatternTileType::Rectangular, "Rectangular".into()),
        (
            PatternTileType::HorizontalHexagonal,
            "Horizontal hexagonal (not drawn yet)".into(),
        ),
        (
            PatternTileType::VerticalHexagonal,
            "Vertical hexagonal (not drawn yet)".into(),
        ),
    ];
    let current = match paint.text("patternTileType") {
        Some("HORIZONTAL_HEXAGONAL") => PatternTileType::HorizontalHexagonal,
        Some("VERTICAL_HEXAGONAL") => PatternTileType::VerticalHexagonal,
        _ => PatternTileType::Rectangular,
    };
    if let Some(v) = pick(
        ui,
        &format!("{label} pattern tile type"),
        Some(&current),
        &types,
    ) {
        return Some((
            None,
            PaintPatch {
                tile_type: Some(v),
                ..Default::default()
            },
            format!("design:{label}:pattern-type"),
        ));
    }
    let aligns = [
        (PatternAlignment::Start, "Start".into()),
        (PatternAlignment::Center, "Center (not drawn yet)".into()),
        (PatternAlignment::End, "End (not drawn yet)".into()),
    ];
    for (field, name) in [
        ("horizontalAlignment", "horizontal"),
        ("verticalAlignment", "vertical"),
    ] {
        let current = match paint.text(field) {
            Some("CENTER") => PatternAlignment::Center,
            Some("END") => PatternAlignment::End,
            _ => PatternAlignment::Start,
        };
        if let Some(v) = pick(
            ui,
            &format!("{label} pattern {name} alignment"),
            Some(&current),
            &aligns,
        ) {
            let mut patch = PaintPatch::default();
            if name == "horizontal" {
                patch.horizontal_alignment = Some(v);
            } else {
                patch.vertical_alignment = Some(v);
            }
            return Some((None, patch, format!("design:{label}:pattern-{name}")));
        }
    }
    None
}
