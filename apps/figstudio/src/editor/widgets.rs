//! The Design panel's controls: a number field whose label scrubs, a colour row (swatch,
//! hex, opacity), and small helpers. Values from several selected layers that differ show as
//! `Mixed`; editing one sets them all.

use egui::{
    Color32, CornerRadius, Frame, Id, Margin, Response, RichText, Sense, Stroke, TextEdit, Ui, vec2,
};

/// The one value every selected layer has, or `None` when they differ (`Mixed`).
pub(crate) fn shared(values: &[f64]) -> Option<f64> {
    let first = *values.first()?;
    values
        .iter()
        .all(|v| (v - first).abs() < 1e-6)
        .then_some(first)
}

/// Shows `v` the way the panel does: up to two decimals, no trailing zeros.
pub(crate) fn fmt(v: f64) -> String {
    // `+ 0.0` turns -0 into 0, so a rotation does not read "-0".
    let r = (v * 100.0).round() / 100.0 + 0.0;
    if r.fract() == 0.0 {
        format!("{r:.0}")
    } else {
        format!("{r}")
    }
}

/// Parses a typed value: a number, or two numbers joined by `+ - * /` (`120/2`, `8*3`). A
/// leading operator applies to `current` (`+10` adds ten).
pub(crate) fn parse(text: &str, current: Option<f64>) -> Option<f64> {
    let t = text.trim().trim_end_matches(['%', '°']).trim();
    if t.is_empty() {
        return None;
    }
    // A leading `+`, `*` or `/` applies to the current value (`-` starts a negative number).
    let relative = t.starts_with(['+', '*', '/']);
    if !relative && let Ok(v) = t.parse::<f64>() {
        return v.is_finite().then_some(v);
    }
    // shortcut: one binary operator, no precedence or parentheses; extend to a small
    // expression parser if users type longer sums.
    let (lhs, op, rhs) = t
        .char_indices()
        .skip(1)
        .find(|(_, c)| matches!(c, '+' | '-' | '*' | '/'))
        .map(|(i, c)| (t[..i].trim(), c, t[i + 1..].trim()))
        .or_else(|| {
            let c = t.chars().next()?;
            matches!(c, '+' | '-' | '*' | '/').then(|| ("", c, t[1..].trim()))
        })?;
    let a = if lhs.is_empty() {
        current?
    } else {
        lhs.parse::<f64>().ok()?
    };
    let b = rhs.parse::<f64>().ok()?;
    let v = match op {
        '+' => a + b,
        '-' => a - b,
        '*' => a * b,
        _ if b != 0.0 => a / b,
        _ => return None,
    };
    v.is_finite().then_some(v)
}

fn has_draft_focus(ui: &Ui, id: Id) -> bool {
    ui.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id))
}

/// The Design panel's one field style: a rounded well holding a badge and the value, with an
/// accent outline while it is typed in. It fills the width it is given.
pub(crate) fn field_frame<R>(ui: &mut Ui, focused: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = crate::theme::of(ui);
    // Exactly one height, whatever sits inside, so fields side by side share their edges.
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), crate::kit::FIELD_H),
        Sense::hover(),
    );
    let radius = CornerRadius::same(crate::kit::FIELD_RADIUS);
    ui.painter()
        .rect_filled(rect, radius, crate::kit::field_fill(&p));
    if focused {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.5, crate::theme::accent(ui.ctx())),
            egui::StrokeKind::Inside,
        );
    }
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(8.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        add,
    )
    .inner
}

/// What labels a number field: a letter or a small icon. Dragging it scrubs the value.
#[derive(Clone, Copy)]
pub(crate) enum Badge<'a> {
    Text(&'a str),
    Icon(crate::icons::Icon),
}

/// A number field: `label` (one or two characters) scrubs the value when dragged; the text
/// box takes a number or a small expression and commits on Enter or when it loses focus.
/// `None` shows `Mixed`. Returns the new value while scrubbing or once committed. It fills the
/// width it is given: put fields side by side with [`pair`].
pub(crate) fn num_field(
    ui: &mut Ui,
    label: &str,
    name: &str,
    value: Option<f64>,
    speed: f64,
    width: f32,
) -> Option<f64> {
    num_field_or(ui, label, name, value, speed, width, "Mixed")
}

/// `num_field` whose empty value shows `hint` (such as `Auto`).
pub(crate) fn num_field_or(
    ui: &mut Ui,
    label: &str,
    name: &str,
    value: Option<f64>,
    speed: f64,
    width: f32,
    hint: &str,
) -> Option<f64> {
    num_field_badge(ui, Badge::Text(label), name, value, speed, width, hint)
}

/// [`num_field_or`] with a [`Badge`]. `_width` is kept for the callers that still pass one.
pub(crate) fn num_field_badge(
    ui: &mut Ui,
    badge: Badge<'_>,
    name: &str,
    value: Option<f64>,
    speed: f64,
    _width: f32,
    hint: &str,
) -> Option<f64> {
    let p = crate::theme::of(ui);
    let mut out = None;
    let field_id = ui.make_persistent_id(("design-field", name));
    let focused = has_draft_focus(ui, field_id);
    field_frame(ui, focused, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let scrub = match badge {
            Badge::Text(text) => ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .font(crate::theme::semibold(12.0))
                        .color(p.text_faint),
                )
                .sense(Sense::drag()),
            ),
            Badge::Icon(icon) => {
                let (rect, r) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::drag());
                crate::icons::paint(ui.painter(), icon, rect, p.text_faint);
                r
            }
        };
        let scrub = scrub.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        crate::a11y::name_field(&scrub, &format!("{name} scrub"));
        crate::a11y::author(&scrub, format!("design.{}.scrub", crate::a11y::slug(name)));
        if scrub.dragged() {
            let d = f64::from(scrub.drag_delta().x) * speed;
            if d != 0.0 {
                out = Some(value.unwrap_or(0.0) + d);
            }
        }
        let draft_id = field_id.with("draft");
        let shown = value.map(fmt).unwrap_or_default();
        let mut text: String = has_draft_focus(ui, field_id)
            .then(|| ui.data(|d| d.get_temp(draft_id)))
            .flatten()
            .unwrap_or_else(|| shown.clone());
        let edit = ui.add(
            TextEdit::singleline(&mut text)
                .id(field_id)
                .frame(Frame::NONE)
                .desired_width(ui.available_width())
                .hint_text(if value.is_none() { hint } else { "" }),
        );
        crate::a11y::name_field(&edit, name);
        crate::a11y::author(&edit, format!("design.{}", crate::a11y::slug(name)));
        let commit = edit.lost_focus()
            || (edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        if edit.has_focus() && !commit {
            ui.data_mut(|d| d.insert_temp(draft_id, text.clone()));
        } else {
            ui.data_mut(|d| d.remove::<String>(draft_id));
        }
        if commit
            && text != shown
            && let Some(v) = parse(&text, value)
        {
            out = Some(v);
        }
    });
    out
}

/// A one-line text field showing `current` that keeps a draft while focused and returns the
/// new text on Enter or when it loses focus (unchanged or blank text returns nothing).
pub(crate) fn text_field(ui: &mut Ui, name: &str, current: &str, width: f32) -> Option<String> {
    text_field_with(ui, name, current, width, Margin::symmetric(10, 5))
}

/// [`text_field`] that also takes an empty text (a field that may be cleared, such as a dash
/// pattern, where empty means none).
pub(crate) fn text_field_allow_empty(
    ui: &mut Ui,
    name: &str,
    current: &str,
    width: f32,
    hint: &str,
) -> Option<String> {
    text_field_impl(
        ui,
        name,
        current,
        width,
        Margin::symmetric(10, 5),
        true,
        hint,
    )
}

/// [`text_field`] with its own inner `margin` (none for a title that lines up with its caption).
pub(crate) fn text_field_with(
    ui: &mut Ui,
    name: &str,
    current: &str,
    width: f32,
    margin: Margin,
) -> Option<String> {
    text_field_impl(ui, name, current, width, margin, false, "")
}

fn text_field_impl(
    ui: &mut Ui,
    name: &str,
    current: &str,
    width: f32,
    margin: Margin,
    allow_empty: bool,
    hint: &str,
) -> Option<String> {
    let field_id = ui.make_persistent_id(("design-text", name));
    let draft_id = field_id.with("draft");
    let mut text: String = has_draft_focus(ui, field_id)
        .then(|| ui.data(|d| d.get_temp(draft_id)))
        .flatten()
        .unwrap_or_else(|| current.to_string());
    let edit = ui.add(
        TextEdit::singleline(&mut text)
            .id(field_id)
            .margin(margin)
            .hint_text(hint)
            .desired_width(width),
    );
    crate::a11y::name_field(&edit, name);
    crate::a11y::author(&edit, format!("design.{}", crate::a11y::slug(name)));
    let commit =
        edit.lost_focus() || (edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
    if edit.has_focus() && !commit {
        ui.data_mut(|d| d.insert_temp(draft_id, text.clone()));
    } else {
        ui.data_mut(|d| d.remove::<String>(draft_id));
    }
    let t = text.trim();
    (commit && t != current && (allow_empty || !t.is_empty())).then(|| t.to_string())
}

/// sRGB bytes of a `Color` value and a paint opacity.
pub(crate) fn rgba_of(color: Option<&figstudio_fig::Val>, opacity: f64) -> [u8; 4] {
    let c = |k: &str| {
        color
            .and_then(|c| c.num(k))
            .map_or(0.0, f64::from)
            .clamp(0.0, 1.0)
    };
    let b = |v: f64| (v * 255.0).round() as u8;
    [b(c("r")), b(c("g")), b(c("b")), b(opacity.clamp(0.0, 1.0))]
}

pub(crate) fn hex_of(rgba: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgba[0], rgba[1], rgba[2])
}

/// A change made in a colour row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ColourChange {
    /// `#RRGGBB`.
    Hex(String),
    /// `0..=1`.
    Opacity(f64),
}

/// A colour well (a round swatch that opens a picker, then the hex) and the opacity %, side by
/// side across the width given. `name` labels the controls for screen readers.
pub(crate) fn colour_row(
    ui: &mut Ui,
    name: &str,
    rgba: [u8; 4],
    revision: u64,
) -> Option<ColourChange> {
    let pct = f64::from(rgba[3]) / 255.0 * 100.0;
    let total = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let mut out = None;
    ui.horizontal(|ui| {
        ui.allocate_ui(vec2(total - 52.0 - gap, crate::kit::FIELD_H), |ui| {
            out = colour_hex(ui, name, Some(rgba), revision).map(ColourChange::Hex);
        });
        ui.allocate_ui(vec2(52.0, crate::kit::FIELD_H), |ui| {
            if let Some(v) = num_field(
                ui,
                "%",
                &format!("{name} opacity"),
                Some(pct.round()),
                1.0,
                34.0,
            ) {
                out = Some(ColourChange::Opacity((v / 100.0).clamp(0.0, 1.0)));
            }
        });
    });
    out
}

/// The solid-colour well: a round swatch that opens a picker, and the hex field. A range with
/// no common solid colour starts blank.
pub(super) fn colour_hex(
    ui: &mut Ui,
    name: &str,
    rgba: Option<[u8; 4]>,
    revision: u64,
) -> Option<String> {
    let p = crate::theme::of(ui);
    let mut out = None;
    let mut colour = rgba.map_or(Color32::GRAY, |c| Color32::from_rgb(c[0], c[1], c[2]));
    // Discard stale drafts when the document changes under the focused field.
    let field_id = ui.make_persistent_id(("design-hex", name));
    let draft_id = field_id.with("draft");
    let mut hex = ui
        .memory(|m| m.has_focus(field_id))
        .then(|| ui.data(|d| d.get_temp::<(u64, String)>(draft_id)))
        .flatten()
        .filter(|(rev, _)| *rev == revision)
        .map_or_else(|| rgba.map(hex_of).unwrap_or_default(), |(_, text)| text);
    let focused = ui.memory(|m| m.has_focus(field_id));
    let field = field_frame(ui, focused, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, swatch) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
        ui.painter().circle_filled(rect.center(), 8.0, colour);
        ui.painter()
            .circle_stroke(rect.center(), 8.0, Stroke::new(1.0, p.separator));
        crate::a11y::name_field(&swatch, &format!("{name} colour"));
        crate::a11y::author(
            &swatch,
            format!("design.{}.swatch", crate::a11y::slug(name)),
        );
        let mut changed = false;
        egui::Popup::from_toggle_button_response(&swatch)
            .style(crate::theme::menu_style)
            .width(232.0)
            .show(|ui| {
                changed = crate::kit::colour_picker(ui, &mut colour);
            });
        if changed {
            out = Some(format!(
                "#{:02X}{:02X}{:02X}",
                colour.r(),
                colour.g(),
                colour.b()
            ));
        }
        ui.add(
            TextEdit::singleline(&mut hex)
                .id(field_id)
                .frame(Frame::NONE)
                .desired_width(ui.available_width()),
        )
    });
    crate::a11y::name_field(&field, &format!("{name} colour hex"));
    crate::a11y::author(&field, format!("design.{}.hex", crate::a11y::slug(name)));
    if field.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft_id, (revision, hex.clone())));
    } else {
        ui.data_mut(|d| d.remove::<(u64, String)>(draft_id));
    }
    let trimmed = hex.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if field.changed() && digits.len() == 6 {
        out = Some(format!("#{digits}"));
    }
    out
}

/// A small icon-free toggle button showing `on` state; returns the click.
pub(crate) fn toggle(ui: &mut Ui, text: &str, name: &str, on: bool) -> Response {
    let r = ui.add(egui::Button::selectable(on, text).min_size(vec2(22.0, 20.0)));
    crate::a11y::name_field(&r, name);
    crate::a11y::author(&r, format!("design.{}", crate::a11y::slug(name)));
    r
}

/// A small text button for a command.
pub(crate) fn button(ui: &mut Ui, text: &str, name: &str) -> Response {
    let r = ui.add(egui::Button::new(text).min_size(vec2(22.0, 20.0)));
    crate::a11y::name_field(&r, name);
    crate::a11y::author(&r, format!("design.{}", crate::a11y::slug(name)));
    r.on_hover_text(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_values_take_numbers_and_one_operator() {
        assert_eq!(parse("12.5", None), Some(12.5));
        assert_eq!(parse("120/2", None), Some(60.0));
        assert_eq!(parse("8*3", None), Some(24.0));
        assert_eq!(parse("+10", Some(5.0)), Some(15.0));
        assert_eq!(
            parse("-3", Some(5.0)),
            Some(-3.0),
            "a negative number, not a difference"
        );
        assert_eq!(parse("50%", None), Some(50.0));
        assert_eq!(parse("1/0", None), None);
        assert_eq!(parse("abc", None), None);
        assert_eq!(parse("*2", None), None, "needs a current value");
    }

    #[test]
    fn shared_values_or_mixed() {
        assert_eq!(shared(&[3.0, 3.0]), Some(3.0));
        assert_eq!(shared(&[3.0, 4.0]), None);
        assert_eq!(shared(&[]), None);
    }
}
