//! Text gestures (click, double-click, drag to select) and the selection and caret overlay,
//! on renderer-resolved layout including instance overrides. Typing is `text_edit`.
use crate::{tab::Tab, text_select, theme};
use egui::{Pos2, Stroke};
use figstudio_render::{
    geom,
    kurbo::{Affine, Point, Rect},
};

fn local_point(tab: &Tab, tf: Affine, origin: Pos2, pos: Pos2) -> Option<Point> {
    if !tf.determinant().is_finite() || tf.determinant().abs() < f64::EPSILON {
        return None;
    }
    let p = tab.view.to_page(origin, pos);
    Some(tf.inverse() * Point::new(f64::from(p.x), f64::from(p.y)))
}

fn at(tab: &Tab, origin: Pos2, pos: Pos2) -> Option<usize> {
    let (_, tf, data) = tab.text_layout()?;
    let local = local_point(tab, tf, origin, pos)?;
    text_select::char_at(&data, local.x, local.y).map(|(i, _)| i)
}

pub fn input(
    response: &egui::Response,
    tab: &mut Tab,
    origin: Pos2,
    enabled: bool,
    double_clicked: bool,
    enter_text: bool,
) {
    if !enabled {
        return;
    }
    if response.clicked()
        && let Some(selection) = tab.text_select
        && let Some(index) = response
            .interact_pointer_pos()
            .and_then(|p| at(tab, origin, p))
    {
        tab.text_select = Some(text_select::Selection {
            anchor: index,
            head: index,
            ..selection
        });
    }
    if double_clicked
        && enter_text
        && let Some((id, tf, data)) = tab.text_layout()
    {
        let local = response
            .interact_pointer_pos()
            .and_then(|p| local_point(tab, tf, origin, p));
        let index = local
            .and_then(|p| text_select::char_at(&data, p.x, p.y))
            .map_or(0, |(i, _)| i);
        let (anchor, head) = if text_select::range_rects(&data, 0, 0).is_none() {
            (index, text_select::characters(&data).len())
        } else if crate::text_edit::editing(tab).is_some()
            && let Some(word) = local.and_then(|p| text_select::word_at(&data, p))
        {
            tab.history.seal_coalesce();
            word
        } else {
            (index, index)
        };
        tab.marquee.clear();
        tab.text_select = Some(text_select::Selection {
            node: id,
            anchor,
            head,
        });
    }
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(selection) = tab.text_select
        && let Some(index) = response
            .ctx
            .input(|i| i.pointer.press_origin())
            .and_then(|p| at(tab, origin, p))
    {
        tab.text_select = Some(text_select::Selection {
            anchor: index,
            head: index,
            ..selection
        });
    }
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some(selection) = tab.text_select
        && let Some(index) = response
            .interact_pointer_pos()
            .and_then(|p| at(tab, origin, p))
    {
        tab.text_select = Some(text_select::Selection {
            head: index,
            ..selection
        });
    }
}

pub fn overlay(painter: &egui::Painter, tab: &Tab, origin: Pos2) {
    let Some(selection) = tab.text_select else {
        return;
    };
    let Some((_, tf, data)) = tab.text_layout() else {
        return;
    };
    // Editing: the caret, and where an input method shows its candidates.
    if crate::text_edit::editing(tab).is_some()
        && let Some((x, top, bottom)) = text_select::caret(&data, selection.head)
    {
        let to_screen = |x: f64, y: f64| {
            let p = tf * Point::new(x, y);
            tab.view
                .to_screen(origin, Pos2::new(p.x as f32, p.y as f32))
        };
        let (a, b) = (to_screen(x, top), to_screen(x, bottom));
        if selection.anchor == selection.head {
            painter.line_segment([a, b], Stroke::new(1.5, theme::ACCENT));
        }
        let mut cursor = egui::Rect::from_two_pos(a, b).expand2(egui::vec2(1.0, 0.0));
        let preedit = crate::text_edit::preedit(painter.ctx());
        if !preedit.is_empty() {
            let font = egui::FontId::proportional((b.y - a.y) * 0.8);
            let galley = painter.layout_no_wrap(preedit, font, egui::Color32::BLACK);
            let area = egui::Rect::from_min_size(a, galley.size());
            painter.rect_filled(area, 0.0, egui::Color32::WHITE);
            painter.line_segment(
                [area.left_bottom(), area.right_bottom()],
                Stroke::new(1.5, theme::ACCENT),
            );
            painter.galley(a, galley, egui::Color32::BLACK);
            // Candidates open after the composed text, not over it.
            cursor = cursor.translate(egui::vec2(area.width(), 0.0));
        }
        painter.ctx().output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                // The input area is the caret: egui-winit passes only `rect` to the OS, and
                // the Japanese candidate window opens beside it (a canvas-sized rect puts it
                // off-screen).
                rect: cursor,
                cursor_rect: cursor,
                should_interrupt_composition: false,
            });
        });
    }
    let (w, h) = geom::size(&data);
    let rects = text_select::range_rects(&data, selection.anchor, selection.head)
        .unwrap_or_else(|| vec![Rect::new(0.0, 0.0, w, h)]);
    for rect in rects {
        let quad = [
            (rect.x0, rect.y0),
            (rect.x1, rect.y0),
            (rect.x1, rect.y1),
            (rect.x0, rect.y1),
        ]
        .map(|(x, y)| {
            let p = tf * Point::new(x, y);
            tab.view
                .to_screen(origin, Pos2::new(p.x as f32, p.y as f32))
        });
        painter.add(egui::Shape::convex_polygon(
            quad.to_vec(),
            theme::ACCENT.gamma_multiply(0.25),
            Stroke::NONE,
        ));
    }
}
