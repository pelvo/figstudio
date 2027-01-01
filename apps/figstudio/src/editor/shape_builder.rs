use std::collections::HashSet;

use egui::{Key, Painter, Pos2, Stroke};
use figstudio_fig::Guid;
use figstudio_fig::edit::EditOp;
use figstudio_render::{
    absolute_transform,
    kurbo::{self, Affine, PathEl, Point},
};

use crate::tab::Tab;

#[derive(Clone)]
pub struct ShapeBuilder {
    pub targets: Vec<Guid>,
    pub regions: Vec<figstudio_fig::edit::shape_builder::Region>,
    pub selected: HashSet<usize>,
    history_state: u64,
    selection: Vec<Guid>,
    parent_to_page: Affine,
}

pub fn begin(tab: &mut Tab, targets: &[Guid]) -> Result<(), String> {
    if targets.is_empty() || targets.len() > 8 {
        return Err("Shape Builder needs between one and eight selected layers".into());
    }
    let parent = tab
        .doc
        .node(targets[0])
        .and_then(|n| n.parent)
        .ok_or_else(|| "Shape Builder needs selected sibling layers".to_string())?;
    if targets
        .iter()
        .any(|id| tab.doc.node(*id).and_then(|n| n.parent) != Some(parent))
    {
        return Err("Shape Builder requires sibling layers".into());
    }
    let parent_to_page = absolute_transform(&tab.doc, parent);
    if !parent_to_page.is_finite() || parent_to_page.determinant().abs() < 1e-12 {
        return Err("The parent transform cannot be inverted".into());
    }
    let regions = figstudio_fig::edit::vector_ops::shape_builder_regions(&tab.doc, targets)
        .map_err(|e| e.to_string())?;
    let mut selection = targets.to_vec();
    selection.sort_unstable();
    tab.shape_builder = Some(ShapeBuilder {
        targets: targets.to_vec(),
        regions,
        selected: HashSet::new(),
        history_state: tab.history.state_id(),
        selection,
        parent_to_page,
    });
    Ok(())
}

pub fn keys(ctx: &egui::Context, tab: &mut Tab) -> bool {
    let Some(state) = tab.shape_builder.as_ref() else {
        return false;
    };
    if stale(tab, state) {
        tab.shape_builder = None;
        return true;
    }
    if ctx.egui_wants_keyboard_input() {
        return false;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        tab.shape_builder = None;
        return true;
    }
    if !ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
        return false;
    }
    if state.selected.is_empty() {
        tab.pending_edit_error = Some("Select at least one region before committing".into());
        return true;
    }
    let state = tab.shape_builder.take().expect("state checked above");
    let mut regions: Vec<_> = state.selected.into_iter().collect();
    regions.sort_unstable();
    let result = super::apply_tab_ops(
        tab,
        &[EditOp::ShapeBuilder {
            targets: state.targets,
            regions,
        }],
        Some("Shape Builder"),
        None,
    );
    if let Some(created) = super::record_tab_error(tab, result).and_then(|ids| ids.first().copied())
    {
        tab.select(Some(created));
    }
    true
}

fn stale(tab: &Tab, state: &ShapeBuilder) -> bool {
    let mut selection = tab.selected();
    selection.sort_unstable();
    selection != state.selection || tab.history.state_id() != state.history_state
}

pub fn cancel_stale(tab: &mut Tab) -> bool {
    if tab
        .shape_builder
        .as_ref()
        .is_some_and(|state| stale(tab, state))
    {
        tab.shape_builder = None;
        true
    } else {
        false
    }
}

pub fn pointer(tab: &mut Tab, point: Point, alt: bool) {
    if cancel_stale(tab) {
        return;
    }
    let Some(state) = tab.shape_builder.as_mut() else {
        return;
    };
    if let Some(index) = figstudio_fig::edit::shape_builder::region_at(&state.regions, point) {
        if alt {
            state.selected.remove(&index);
        } else {
            state.selected.insert(index);
        }
    }
}

pub fn paint(painter: &Painter, origin: Pos2, tab: &Tab) {
    let Some(state) = tab.shape_builder.as_ref() else {
        return;
    };
    let hovered = painter
        .ctx()
        .input(|i| i.pointer.hover_pos())
        .filter(|p| painter.clip_rect().contains(*p))
        .and_then(|pos| {
            let point = tab.view.to_page(origin, pos);
            let local =
                state.parent_to_page.inverse() * Point::new(f64::from(point.x), f64::from(point.y));
            figstudio_fig::edit::shape_builder::region_at(&state.regions, local)
        });
    for (index, region) in state.regions.iter().enumerate() {
        let mut contours: Vec<Vec<Pos2>> = Vec::new();
        let page_path = state.parent_to_page * region.outline.clone();
        kurbo::flatten(page_path.elements().iter().copied(), 0.5, |el| match el {
            PathEl::MoveTo(p) => contours.push(vec![
                tab.view
                    .to_screen(origin, Pos2::new(p.x as f32, p.y as f32)),
            ]),
            PathEl::LineTo(p) => {
                if let Some(path) = contours.last_mut() {
                    path.push(
                        tab.view
                            .to_screen(origin, Pos2::new(p.x as f32, p.y as f32)),
                    );
                }
            }
            PathEl::ClosePath => {}
            PathEl::QuadTo(_, _) | PathEl::CurveTo(_, _, _) => {}
        });
        let color = if state.selected.contains(&index) {
            crate::theme::palette(painter.ctx()).warning
        } else {
            crate::theme::accent(painter.ctx())
        };
        for points in contours.into_iter().filter(|points| points.len() > 1) {
            painter.add(egui::Shape::Path(egui::epaint::PathShape::closed_line(
                points,
                Stroke::new(if hovered == Some(index) { 3.5 } else { 1.5 }, color),
            )));
        }
    }
}

pub fn click(tab: &mut Tab, origin: Pos2, pos: Pos2, alt: bool) {
    let page = tab.view.to_page(origin, pos);
    let page_point = Point::new(f64::from(page.x), f64::from(page.y));
    let parent_point = tab
        .shape_builder
        .as_ref()
        .map(|state| state.parent_to_page.inverse() * page_point);
    if let Some(point) = parent_point {
        pointer(tab, point, alt);
    }
}

#[cfg(test)]
#[path = "shape_builder_tests.rs"]
mod tests;
