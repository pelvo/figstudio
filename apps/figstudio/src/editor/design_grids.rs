//! Layout grids on frames in the Design panel: square grids, and columns or rows. The engine
//! stores them as `layoutGrids`; this module reads them into `GridSpec` values, edits the list
//! and writes the whole list back with `SetLayoutGrids`.

use egui::{Rect, Ui};
use figstudio_fig::edit::{EditOp, GridSpec, StripeSpec};
use figstudio_fig::{Guid, Val};

use crate::icons::Icon;
use crate::kit;
use crate::tab::Tab;

use super::apply_tab_ops_ui;
use super::design_gradient::hex8;
use super::design_styles::{self, Slot, StyleCard};
use super::widgets::{ColourChange, colour_row, num_field, rgba_of};

/// The grid kinds the panel offers, as `(key, label)`.
const KINDS: [(&str, &str); 3] = [
    ("square", "Square grid"),
    ("columns", "Columns"),
    ("rows", "Rows"),
];

/// The alignments of a columns or rows grid, as `(stored, label)`.
const ALIGNS: [(&str, &str); 4] = [
    ("stretch", "Stretch"),
    ("min", "Start"),
    ("center", "Center"),
    ("max", "End"),
];

/// Reads a frame's `layoutGrids` into grid specs, keeping colour (with alpha) and visibility.
fn read(list: &Val) -> Vec<GridSpec> {
    list.items()
        .iter()
        .map(|item| {
            let color = item.get("color");
            let alpha = color.and_then(|c| c.num("a")).map_or(1.0, f64::from);
            let hex = Some(hex8(rgba_of(color, alpha)));
            let visible = Some(item.flag("visible") != Some(false));
            let num = |key: &str| item.num(key).map(f64::from);
            if item.text("pattern") != Some("STRIPES") {
                return GridSpec::Grid {
                    size: num("sectionSize").unwrap_or(10.0),
                    hex,
                    visible,
                };
            }
            let stripes = StripeSpec {
                count: num("numSections").map_or(5, |n| n.max(1.0) as u32),
                align: item.text("type").map(str::to_ascii_lowercase),
                gutter: num("gutterSize"),
                offset: num("offset"),
                size: num("sectionSize"),
                hex,
                visible,
            };
            if item.text("axis") == Some("Y") {
                GridSpec::Rows(stripes)
            } else {
                GridSpec::Columns(stripes)
            }
        })
        .collect()
}

fn kind_key(grid: &GridSpec) -> &'static str {
    match grid {
        GridSpec::Grid { .. } => "square",
        GridSpec::Columns(_) => "columns",
        GridSpec::Rows(_) => "rows",
    }
}

/// `grid` as another kind, keeping its colour, visibility and size where the kinds share them.
fn retype(grid: &GridSpec, to: &str) -> GridSpec {
    let (hex, visible, size) = match grid {
        GridSpec::Grid { size, hex, visible } => (hex.clone(), *visible, Some(*size)),
        GridSpec::Columns(s) | GridSpec::Rows(s) => (s.hex.clone(), s.visible, s.size),
    };
    let stripes = |align: &str| StripeSpec {
        count: 4,
        align: Some(align.to_owned()),
        gutter: Some(20.0),
        offset: None,
        size: None,
        hex: hex.clone(),
        visible,
    };
    match to {
        "columns" => GridSpec::Columns(stripes("stretch")),
        "rows" => GridSpec::Rows(stripes("stretch")),
        _ => GridSpec::Grid {
            size: size.unwrap_or(10.0),
            hex,
            visible,
        },
    }
}

/// The Layout grid card of the selected frames. Only shown when every target is a frame (a
/// group keeps no grids of its own, and other layers have none).
pub(super) fn section(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let frames = ids.iter().all(|id| {
        tab.doc.node(*id).is_some_and(|n| {
            matches!(n.kind.as_str(), "FRAME" | "SYMBOL" | "INSTANCE")
                && !figstudio_fig::edit::groups::is_group(n)
        })
    });
    if !frames {
        return;
    }
    let lists: Vec<Vec<GridSpec>> = ids
        .iter()
        .filter_map(|id| tab.doc.node(*id))
        .map(|n| n.data.get("layoutGrids").map(read).unwrap_or_default())
        .collect();
    let Some(first) = lists.first().cloned() else {
        return;
    };
    if lists.iter().any(|l| *l != first) {
        return;
    }
    let mut list = first.clone();
    let mut changed: Option<&str> = None;
    let revision = tab.doc.revision;
    let style = StyleCard::new(tab, ids, Slot::Grid);
    let add_button = (!style.locked()).then_some("Add layout grid");
    let mut control = |ui: &mut Ui, at: Rect| style.control(ui, at);
    let add = kit::card_with_control(
        ui,
        "Layout grid",
        add_button,
        !first.is_empty() || style.locked(),
        &mut control,
        |ui| {
            style.body(ui, |ui| {
                let mut remove = None;
                for (i, grid) in first.iter().enumerate() {
                    let n = i + 1;
                    ui.horizontal(|ui| {
                        let gap = ui.spacing().item_spacing.x;
                        let shown = KINDS
                            .iter()
                            .find(|(k, _)| *k == kind_key(grid))
                            .map_or("Grid", |(_, l)| *l);
                        let options: Vec<(String, String)> = KINDS
                            .iter()
                            .map(|(k, l)| (k.to_string(), l.to_string()))
                            .collect();
                        let current = kind_key(grid).to_string();
                        let width = ui.available_width() - 2.0 * (kit::SMALL_H + gap);
                        if let Some(to) = kit::select(
                            ui,
                            &format!("Grid {n} type"),
                            shown,
                            Some(&current),
                            &options,
                            Some(width.max(80.0)),
                        ) {
                            list[i] = retype(grid, &to);
                            changed = Some("Layout grid type");
                        }
                        let visible = match grid {
                            GridSpec::Grid { visible, .. } => *visible,
                            GridSpec::Columns(s) | GridSpec::Rows(s) => s.visible,
                        }
                        .unwrap_or(true);
                        let eye = if visible { Icon::Eye } else { Icon::EyeOff };
                        if kit::icon_toggle_small(ui, eye, &format!("Grid {n} visible"), visible)
                            .clicked()
                        {
                            set_visible(&mut list[i], !visible);
                            changed = Some("Layout grid visibility");
                        }
                        if kit::icon_action_small(ui, Icon::Minus, &format!("Remove grid {n}"))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                    if let Some(v) = field_values(ui, grid, n) {
                        list[i] = v;
                        changed = Some("Layout grid size");
                    }
                    let colour = ui
                        .horizontal(|ui| {
                            colour_row(ui, &format!("Grid {n}"), grid_rgba(grid), revision)
                        })
                        .inner;
                    if let Some(change) = colour {
                        list[i] = recolour(grid, change);
                        changed = Some("Layout grid colour");
                    }
                }
                if let Some(i) = remove {
                    list.remove(i);
                    changed = Some("Remove layout grid");
                }
            });
        },
    );
    if let Some(action) = style.take() {
        design_styles::apply(tab, Slot::Grid, ids, action);
    }
    if add {
        list.push(GridSpec::Grid {
            size: 10.0,
            hex: None,
            visible: Some(true),
        });
        changed = Some("Add layout grid");
    }
    if let Some(label) = changed {
        let ops: Vec<EditOp> = ids
            .iter()
            .map(|&target| EditOp::SetLayoutGrids {
                target,
                grids: list.clone(),
            })
            .collect();
        let _ = apply_tab_ops_ui(tab, &ops, Some(label), None);
    }
}

fn set_visible(grid: &mut GridSpec, on: bool) {
    match grid {
        GridSpec::Grid { visible, .. } => *visible = Some(on),
        GridSpec::Columns(s) | GridSpec::Rows(s) => s.visible = Some(on),
    }
}

/// The colour and opacity of a grid from its stored `#RRGGBBAA` (opaque red when unset).
fn grid_rgba(grid: &GridSpec) -> [u8; 4] {
    parse_rgba(grid_hex(grid)).unwrap_or([255, 0, 0, 255])
}

fn grid_hex(grid: &GridSpec) -> Option<&str> {
    match grid {
        GridSpec::Grid { hex, .. } => hex.as_deref(),
        GridSpec::Columns(s) | GridSpec::Rows(s) => s.hex.as_deref(),
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA`; an alpha of 255 when none is given.
fn parse_rgba(hex: Option<&str>) -> Option<[u8; 4]> {
    let digits = hex?.trim_start_matches('#');
    if !matches!(digits.len(), 6 | 8) || !digits.is_ascii() {
        return None;
    }
    let ch = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some([
        ch(0)?,
        ch(2)?,
        ch(4)?,
        if digits.len() == 8 { ch(6)? } else { 255 },
    ])
}

/// The grid with its colour changed: a new RGB keeps the alpha, a new opacity keeps the RGB.
fn recolour(grid: &GridSpec, change: ColourChange) -> GridSpec {
    let current = grid_rgba(grid);
    let next = match change {
        ColourChange::Hex(hex) => match parse_rgba(Some(hex.as_str())) {
            Some(c) => [c[0], c[1], c[2], current[3]],
            None => current,
        },
        ColourChange::Opacity(o) => [
            current[0],
            current[1],
            current[2],
            (o * 255.0).round() as u8,
        ],
    };
    let hex = Some(hex8(next));
    match grid.clone() {
        GridSpec::Grid { size, visible, .. } => GridSpec::Grid { size, hex, visible },
        GridSpec::Columns(mut s) => {
            s.hex = hex;
            GridSpec::Columns(s)
        }
        GridSpec::Rows(mut s) => {
            s.hex = hex;
            GridSpec::Rows(s)
        }
    }
}

/// The numeric fields of one grid: the square size, or a stripes grid's count, gutter and (when
/// it is not stretched) width. Returns the grid with an edited field.
fn field_values(ui: &mut Ui, grid: &GridSpec, n: usize) -> Option<GridSpec> {
    match grid {
        GridSpec::Grid { size, hex, visible } => num_field(
            ui,
            "Size",
            &format!("Grid {n} size"),
            Some(*size),
            1.0,
            60.0,
        )
        .map(|v| GridSpec::Grid {
            size: v.max(1.0),
            hex: hex.clone(),
            visible: *visible,
        }),
        GridSpec::Columns(s) | GridSpec::Rows(s) => {
            let mut next = s.clone();
            let mut edited = false;
            let current = s.align.clone().unwrap_or_else(|| "stretch".to_owned());
            let options: Vec<(String, String)> = ALIGNS
                .iter()
                .map(|(k, l)| (k.to_string(), l.to_string()))
                .collect();
            let shown = ALIGNS
                .iter()
                .find(|(k, _)| *k == current)
                .map_or("Stretch", |(_, l)| *l);
            if let Some(v) = kit::select(
                ui,
                &format!("Grid {n} align"),
                shown,
                Some(&current),
                &options,
                None,
            ) {
                next.align = Some(v);
                edited = true;
            }
            let stretched = next.align.as_deref().is_none_or(|a| a == "stretch");
            ui.columns(2, |cols| {
                let count = num_field(
                    &mut cols[0],
                    "#",
                    &format!("Grid {n} count"),
                    Some(f64::from(s.count)),
                    1.0,
                    40.0,
                );
                let gutter = num_field(
                    &mut cols[1],
                    "Gap",
                    &format!("Grid {n} gutter"),
                    Some(s.gutter.unwrap_or(0.0)),
                    1.0,
                    40.0,
                );
                if let Some(v) = count {
                    next.count = v.round().clamp(1.0, 1000.0) as u32;
                    edited = true;
                }
                if let Some(v) = gutter {
                    next.gutter = Some(v.max(0.0));
                    edited = true;
                }
            });
            if next.align.as_deref() != Some("center") {
                let (badge, field) = if stretched {
                    ("Margin", "margin")
                } else {
                    ("Offset", "offset")
                };
                if let Some(v) = num_field(
                    ui,
                    badge,
                    &format!("Grid {n} {field}"),
                    Some(s.offset.unwrap_or(0.0)),
                    1.0,
                    60.0,
                ) {
                    next.offset = Some(v.max(0.0));
                    edited = true;
                }
            }
            if !stretched {
                let width = num_field(
                    ui,
                    "W",
                    &format!("Grid {n} width"),
                    Some(s.size.unwrap_or(0.0)),
                    1.0,
                    60.0,
                );
                if let Some(v) = width {
                    next.size = Some(v.max(0.0));
                    edited = true;
                }
            }
            edited.then_some(match grid {
                GridSpec::Columns(_) => GridSpec::Columns(next),
                _ => GridSpec::Rows(next),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recolouring_a_grid_keeps_the_other_channel() {
        let g = GridSpec::Grid {
            size: 10.0,
            hex: Some("#FF000080".into()),
            visible: Some(true),
        };
        let by_hex = recolour(&g, ColourChange::Hex("#00FF00".into()));
        assert_eq!(grid_hex(&by_hex), Some("#00FF0080"));
        let by_opacity = recolour(&g, ColourChange::Opacity(1.0));
        assert_eq!(grid_hex(&by_opacity), Some("#FF0000FF"));
    }

    #[test]
    fn retyping_a_grid_keeps_its_colour_and_visibility() {
        let square = GridSpec::Grid {
            size: 12.0,
            hex: Some("#FF000080".into()),
            visible: Some(false),
        };
        let columns = retype(&square, "columns");
        let GridSpec::Columns(s) = &columns else {
            panic!("columns: {columns:?}");
        };
        assert_eq!(s.hex.as_deref(), Some("#FF000080"));
        assert_eq!(s.visible, Some(false));
        assert_eq!(kind_key(&retype(&columns, "square")), "square");
        assert!(matches!(retype(&square, "rows"), GridSpec::Rows(_)));
    }
}
