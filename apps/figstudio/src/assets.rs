//! The sidebar's Assets tab: local components (click to place one in the middle of the view,
//! or drag one onto the canvas), styles (click to apply to the selection) and variables (a
//! table of values per mode, editable in place).

use std::sync::Arc;

use egui::{Color32, Id, Pos2, RichText, Sense, Ui, vec2};
use figstudio_fig::edit::variables::{
    CodePlatform, VarScope, VarType, VarValue, code_syntax_of, paint_scopes_allow, scopes_of,
};
use figstudio_fig::edit::{BindField, EditOp, StyleKind as EditStyleKind};
use figstudio_fig::tokens::{Style, StyleKind, Tokens};
use figstudio_fig::{Document, Guid, Node, Val};

use crate::editor::apply_tab_ops;
use crate::tab::Tab;
use crate::theme;

/// What the Assets tab lists, built once per document revision.
#[derive(Clone, Default)]
pub(crate) struct Index {
    revision: u64,
    doc: u64,
    pub components: Vec<(Guid, String)>,
    styles: Vec<StyleRow>,
    collections: Vec<CollectionRow>,
}

#[derive(Clone)]
struct StyleRow {
    id: Guid,
    name: String,
    /// The slot it binds: `fill`, `text`, `effect` or `grid`.
    slot: &'static str,
    swatch: Option<Color32>,
    preview: Option<String>,
}

#[derive(Clone)]
struct CollectionRow {
    id: Guid,
    name: String,
    modes: Vec<(Guid, String)>,
    variables: Vec<VariableRow>,
}

#[derive(Clone)]
struct VariableRow {
    id: Guid,
    name: String,
    kind: Option<VarType>,
    /// Per mode, in the collection's mode order.
    values: Vec<Option<Val>>,
}

impl Index {
    /// The variables of `kind` whose scopes let them drive `field`, plus unbound.
    pub(crate) fn binding_options(
        &self,
        doc: &Document,
        kind: VarType,
        field: BindField,
    ) -> Vec<(Option<Guid>, String)> {
        self.options_where(doc, kind, |n| field.accepted_by(n))
    }

    /// The colour variables whose scopes let them drive `node`'s paint list `paint_field`, plus
    /// unbound.
    pub(crate) fn paint_binding_options(
        &self,
        doc: &Document,
        node: &Node,
        paint_field: &str,
    ) -> Vec<(Option<Guid>, String)> {
        self.options_where(doc, VarType::Color, |variable| {
            paint_scopes_allow(variable, node, paint_field)
        })
    }

    fn options_where(
        &self,
        doc: &Document,
        kind: VarType,
        allows: impl Fn(&Node) -> bool,
    ) -> Vec<(Option<Guid>, String)> {
        let mut options = vec![(None, "Unbound".into())];
        options.extend(
            self.variables_of_kind(kind)
                .filter(|(id, _)| doc.node(*id).is_some_and(&allows))
                .map(|(id, label)| (Some(id), label)),
        );
        options
    }

    fn variables_of_kind(&self, kind: VarType) -> impl Iterator<Item = (Guid, String)> + '_ {
        self.collections.iter().flat_map(move |collection| {
            collection
                .variables
                .iter()
                .filter(move |var| var.kind == Some(kind))
                .map(|var| (var.id, format!("{} / {}", collection.name, var.name)))
        })
    }
}

/// Asks the Assets tab of `tab` to open its Variables section, scrolled into view, on its next
/// frame.
pub(crate) fn show_variables(ctx: &egui::Context, tab: u64) {
    ctx.data_mut(|d| d.insert_temp(Id::new(("assets-show-variables", tab)), true));
}

/// The index for `tab`'s document, rebuilt when the document changes.
pub(crate) fn index(ctx: &egui::Context, tab: &Tab) -> Arc<Index> {
    let key = Id::new(("assets-index", tab.id));
    let (doc, revision) = (tab.doc.instance, tab.doc.revision);
    if let Some(i) = ctx.data(|d| d.get_temp::<Arc<Index>>(key))
        && i.revision == revision
        && i.doc == doc
    {
        return i;
    }
    let i = Arc::new(build(tab, doc, revision));
    ctx.data_mut(|d| d.insert_temp(key, i.clone()));
    i
}

fn build(tab: &Tab, doc_id: u64, revision: u64) -> Index {
    let doc = &tab.doc;
    let tokens = Tokens::new(doc);
    let mut styles: Vec<StyleRow> = tokens
        .styles()
        .filter_map(|s| {
            let slot = match s.kind {
                StyleKind::Fill | StyleKind::Stroke => "fill",
                StyleKind::Text => "text",
                StyleKind::Effect => "effect",
                StyleKind::Grid => "grid",
                StyleKind::Other(_) => return None,
            };
            Some(StyleRow {
                id: s.id,
                name: s.name.clone(),
                slot,
                swatch: style_swatch(s),
                preview: style_preview(s),
            })
        })
        .collect();
    styles.sort_by(|a, b| (a.slot, a.name.to_lowercase()).cmp(&(b.slot, b.name.to_lowercase())));
    let mut collections: Vec<CollectionRow> = tokens
        .collections()
        .map(|c| {
            let modes: Vec<(Guid, String)> =
                c.modes.iter().map(|m| (m.id, m.name.clone())).collect();
            let mut variables: Vec<VariableRow> = tokens
                .variables()
                .filter(|v| v.collection == Some(c.id))
                .map(|v| VariableRow {
                    id: v.id,
                    name: v.name.clone(),
                    kind: match v.resolved_type.as_deref() {
                        Some("COLOR") => Some(VarType::Color),
                        Some("FLOAT") => Some(VarType::Number),
                        Some("STRING") => Some(VarType::String),
                        Some("BOOLEAN") => Some(VarType::Bool),
                        _ => None,
                    },
                    values: modes
                        .iter()
                        .map(|(m, _)| {
                            v.values
                                .iter()
                                .find(|mv| mv.mode == Some(*m))
                                .and_then(|mv| mv.data.get("value").map(|x| x.clone().into_owned()))
                        })
                        .collect(),
                })
                .collect();
            variables.sort_by_key(|v| v.name.to_lowercase());
            CollectionRow {
                id: c.id,
                name: c.name.clone(),
                modes,
                variables,
            }
        })
        .collect();
    collections.sort_by_key(|c| c.name.to_lowercase());
    Index {
        revision,
        doc: doc_id,
        components: crate::editor::local_components(doc),
        styles,
        collections,
    }
}

/// The colour of a style's first paint, when it is a solid: the swatch a style row shows.
pub(crate) fn style_swatch(style: &Style) -> Option<Color32> {
    style
        .paints
        .as_ref()
        .and_then(|p| p.items().first().map(|p| p.clone().into_owned()))
        .filter(|p| p.text("type") == Some("SOLID"))
        .map(|p| {
            let [r, g, b, a] =
                crate::editor::rgba_of(p.get("color"), p.num("opacity").map_or(1.0, f64::from));
            Color32::from_rgba_unmultiplied(r, g, b, a)
        })
}

fn style_preview(style: &Style) -> Option<String> {
    let summarize = |items: &[Val], describe: fn(&Val) -> String| {
        let (first, rest) = items.split_first()?;
        let label = describe(first);
        Some(if rest.is_empty() {
            label
        } else {
            format!("{label} +{}", rest.len())
        })
    };
    match style.kind {
        StyleKind::Text => {
            let font = style.data.get("fontName");
            let family = font
                .and_then(|v| v.text("family"))
                .filter(|s| !s.is_empty())
                .unwrap_or("Text");
            let mut label = family.to_owned();
            if let Some(face) = font.and_then(|v| v.text("style")).filter(|s| !s.is_empty()) {
                label.push(' ');
                label.push_str(face);
            }
            if let Some(size) = style
                .data
                .num("fontSize")
                .filter(|v| v.is_finite() && *v > 0.0)
            {
                label.push_str(&format!(" · {size}"));
            }
            Some(label)
        }
        StyleKind::Effect => summarize(style.effects.as_ref()?.items(), |effect| {
            let kind = match effect.text("type") {
                Some("DROP_SHADOW") => "Drop shadow",
                Some("INNER_SHADOW") => "Inner shadow",
                Some("FOREGROUND_BLUR") => "Layer blur",
                Some("BACKGROUND_BLUR") => "Background blur",
                Some("NOISE") => "Noise",
                Some("GRAIN") => "Texture",
                _ => "Effect",
            };
            effect
                .num("radius")
                .filter(|v| v.is_finite())
                .map_or_else(|| kind.to_owned(), |radius| format!("{kind} · {radius} px"))
        }),
        StyleKind::Grid => summarize(style.grids.as_ref()?.items(), |grid| {
            match (grid.text("pattern"), grid.text("axis")) {
                (Some("GRID"), _) => grid
                    .num("sectionSize")
                    .filter(|v| v.is_finite())
                    .map_or_else(
                        || "Square grid".into(),
                        |size| format!("Square grid · {size} px"),
                    ),
                (Some("STRIPES"), Some(axis @ ("X" | "Y"))) => {
                    let kind = if axis == "X" { "Columns" } else { "Rows" };
                    grid.num("numSections")
                        .filter(|v| v.is_finite())
                        .map_or_else(|| kind.into(), |count| format!("{kind} · {count}"))
                }
                _ => "Layout grid".into(),
            }
        }),
        _ => None,
    }
}

/// The Assets tab.
pub fn assets(ui: &mut Ui, tab: &mut Tab, filter: &str) {
    let filter = filter.trim().to_lowercase();
    let index = index(ui.ctx(), tab);
    let shown = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
    egui::ScrollArea::vertical()
        .id_salt("assets")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::CollapsingHeader::new(RichText::new("Components").strong())
                .default_open(true)
                .show(ui, |ui| {
                    let mut any = false;
                    for (id, label) in index.components.iter().filter(|(_, l)| shown(l)) {
                        any = true;
                        component_row(ui, tab, *id, label);
                    }
                    if !any {
                        ui.label(RichText::new("No components").color(theme::of(ui).text_dim));
                    }
                });
            egui::CollapsingHeader::new(RichText::new("Styles").strong())
                .default_open(true)
                .show(ui, |ui| {
                    let mut any = false;
                    for s in index.styles.iter().filter(|s| shown(&s.name)) {
                        any = true;
                        style_row(ui, tab, s);
                    }
                    if !any {
                        ui.label(RichText::new("No styles").color(theme::of(ui).text_dim));
                    }
                    create_styles(ui, tab);
                });
            let reveal = ui
                .data_mut(|d| d.remove_temp::<bool>(Id::new(("assets-show-variables", tab.id))))
                .is_some();
            let variables = egui::CollapsingHeader::new(RichText::new("Variables").strong())
                .default_open(true)
                .open(reveal.then_some(true))
                .show(ui, |ui| {
                    for c in &index.collections {
                        collection(ui, tab, &index, c, &shown);
                    }
                    let r = ui.button("+ Collection");
                    crate::a11y::author(&r, "assets.add-collection");
                    if r.clicked() {
                        let n = index.collections.len() + 1;
                        let _ = apply_tab_ops(
                            tab,
                            &[EditOp::CreateVariableCollection {
                                name: format!("Collection {n}"),
                                modes: Vec::new(),
                            }],
                            Some("Add collection"),
                            None,
                        );
                    }
                });
            if reveal {
                variables
                    .header_response
                    .scroll_to_me(Some(egui::Align::TOP));
            }
        });
}

/// Places and selects an instance centred on `at` in its parent's coordinates.
fn place(tab: &mut Tab, symbol: Guid, parent: Guid, at: (f64, f64)) {
    let (w, h) = tab.doc.node(symbol).map_or((0.0, 0.0), |n| {
        let (_, _, w, h) = crate::editor::local_xywh(&n.data);
        (w, h)
    });
    if let Ok(ids) = apply_tab_ops(
        tab,
        &[EditOp::InstantiateComponent {
            symbol,
            parent,
            x: (at.0 - w / 2.0).round(),
            y: (at.1 - h / 2.0).round(),
        }],
        Some("Place component"),
        None,
    ) && let Some(&id) = ids.first()
    {
        tab.select(Some(id));
    }
}

fn drop_component(tab: &mut Tab, symbol: Guid, at: Pos2) {
    use figstudio_fig::edit::space::{size, world_transform};
    use figstudio_render::kurbo::Point;

    let point = (f64::from(at.x), f64::from(at.y));
    let (parent, local) = tab
        .pick_cache
        .page_chain(tab, Point::from(point))
        .into_iter()
        .rev()
        .find_map(|id| {
            let node = tab.doc.node(id)?;
            if node.kind != "FRAME" || figstudio_fig::edit::groups::is_group(node) {
                return None;
            }
            let (x, y) = world_transform(&tab.doc, id).inverse()?.apply(point);
            let (w, h) = size(&node.data);
            // An unclipped child can be hit beyond its frame; drop only inside the frame itself.
            ((0.0..=w).contains(&x) && (0.0..=h).contains(&y)).then_some((id, (x, y)))
        })
        .unwrap_or((tab.page, point));
    place(tab, symbol, parent, local);
}

fn component_row(ui: &mut Ui, tab: &mut Tab, id: Guid, label: &str) {
    let p = theme::of(ui);
    let r = ui.add(
        egui::Label::new(RichText::new(format!("◇  {label}")).color(p.component))
            .sense(Sense::click_and_drag())
            .truncate(),
    );
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Place {label}"))
    });
    crate::a11y::author(&r, format!("assets.component.{id}"));
    let r = r.on_hover_text("Click to place in the middle of the view, or drag onto the canvas");
    let canvas = tab.canvas_rect;
    if r.clicked()
        && let Some(c) = canvas
    {
        let at = tab.view.to_page(c.min, c.center());
        place(tab, id, tab.page, (f64::from(at.x), f64::from(at.y)));
    }
    if r.dragged()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        // The component's name follows the pointer while it is dragged.
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::new("assets-drag"),
        ));
        let g = painter.layout_no_wrap(label.to_string(), egui::FontId::proportional(12.0), p.text);
        let rect = egui::Rect::from_min_size(pos + vec2(12.0, 8.0), g.size() + vec2(12.0, 6.0));
        painter.rect_filled(rect, 4.0, p.field);
        painter.galley(rect.min + vec2(6.0, 3.0), g, p.text);
    }
    if r.drag_stopped()
        && let (Some(c), Some(pos)) = (canvas, ui.ctx().pointer_latest_pos())
        && c.contains(pos)
    {
        let at = tab.view.to_page(c.min, pos);
        drop_component(tab, id, at);
    }
}

fn create_styles(ui: &mut Ui, tab: &mut Tab) {
    let selection = tab.selected();
    let [source] = selection.as_slice() else {
        return;
    };
    let source = *source;
    let Some(node) = tab.doc.node(source) else {
        return;
    };
    if matches!(node.kind.as_str(), "DOCUMENT" | "CANVAS") {
        return;
    }
    let has = |field| {
        node.data
            .get(field)
            .is_some_and(|value| !value.items().is_empty())
    };
    let available = [
        ("Fill", EditStyleKind::Paint, has("fillPaints")),
        ("Text", EditStyleKind::Text, node.kind == "TEXT"),
        ("Effect", EditStyleKind::Effect, has("effects")),
        ("Grid", EditStyleKind::Grid, has("layoutGrids")),
    ];
    let name = node.name.trim().to_owned();
    ui.horizontal_wrapped(|ui| {
        for (label, kind, _) in available.into_iter().filter(|(_, _, available)| *available) {
            let action = format!("Create {} style from selection", label.to_ascii_lowercase());
            if crate::editor::button(ui, &format!("+ {label} style"), &action).clicked() {
                let result = apply_tab_ops(
                    tab,
                    &[EditOp::CreateStyle {
                        kind,
                        name: format!("{name} {label}").trim().to_owned(),
                        from_node: Some(source),
                        paints: None,
                        effects: None,
                    }],
                    Some(&action),
                    None,
                );
                crate::editor::record_tab_error(tab, result);
            }
        }
    });
}

fn style_row(ui: &mut Ui, tab: &mut Tab, s: &StyleRow) {
    let p = theme::of(ui);
    let r = ui
        .horizontal(|ui| {
            let (sw, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            match s.swatch {
                Some(c) => {
                    ui.painter().rect_filled(sw, 2.0, c);
                }
                None => {
                    let icon = match s.slot {
                        "text" => crate::icons::Icon::Text,
                        "grid" => crate::icons::Icon::Grid,
                        _ => crate::icons::Icon::Sparkle,
                    };
                    crate::icons::paint(ui.painter(), icon, sw, p.text_faint);
                }
            }
            ui.add(egui::Label::new(&s.name).sense(Sense::click()).truncate())
        })
        .inner;
    if let Some(preview) = &s.preview {
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.add(egui::Label::new(RichText::new(preview).small().color(p.text_dim)).truncate())
                .on_hover_text(preview);
        });
    }
    let what = if s.slot == "fill" {
        "Click: fill · Shift-click: stroke"
    } else {
        "Click to apply to the selection"
    };
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Apply {}", s.name))
    });
    crate::a11y::author(&r, format!("assets.style.{}", s.id));
    let r = r.on_hover_text(what);
    if r.clicked() {
        let slot = if s.slot == "fill" && ui.input(|i| i.modifiers.shift) {
            "stroke"
        } else {
            s.slot
        };
        let ops: Vec<EditOp> = tab
            .selected()
            .into_iter()
            .filter(|id| slot != "text" || tab.doc.node(*id).is_some_and(|n| n.kind == "TEXT"))
            .map(|target| EditOp::BindStyle {
                target,
                slot: slot.into(),
                style: Some(s.id),
            })
            .collect();
        if !ops.is_empty() {
            let _ = apply_tab_ops(tab, &ops, Some("Apply style"), None);
        }
    }
}

fn hex_with_alpha(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// One collection: its variables by mode, add a variable or a mode.
fn collection(
    ui: &mut Ui,
    tab: &mut Tab,
    index: &Index,
    c: &CollectionRow,
    shown: &dyn Fn(&str) -> bool,
) {
    egui::CollapsingHeader::new(&c.name)
        .id_salt(("assets-collection", c.id))
        .default_open(true)
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt(("assets-table", c.id))
                .show(ui, |ui| {
                    egui::Grid::new(("assets-grid", c.id))
                        .striped(true)
                        // A field never grows past its column, so the columns start wide enough.
                        .min_col_width(72.0)
                        .spacing(vec2(8.0, 4.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new("Name").color(theme::of(ui).text_dim));
                            for (m, name) in &c.modes {
                                let label = format!("{} mode name", c.name);
                                if let Some(n) = crate::editor::text_field(
                                    ui,
                                    &format!("{label} {m}"),
                                    name,
                                    70.0,
                                ) {
                                    let _ = apply_tab_ops(
                                        tab,
                                        &[EditOp::RenameVariableMode {
                                            collection: c.id,
                                            mode: *m,
                                            name: n,
                                        }],
                                        Some("Rename mode"),
                                        None,
                                    );
                                }
                            }
                            ui.end_row();
                            for v in c.variables.iter().filter(|v| shown(&v.name)) {
                                variable_row(ui, tab, index, c, v);
                                ui.end_row();
                            }
                        });
                });
            ui.horizontal_wrapped(|ui| {
                for (text, kind, value) in [
                    (
                        "+ Colour",
                        VarType::Color,
                        VarValue::Color("#000000".into()),
                    ),
                    ("+ Number", VarType::Number, VarValue::Number(0.0)),
                    ("+ Text", VarType::String, VarValue::String(String::new())),
                    ("+ Boolean", VarType::Bool, VarValue::Bool(false)),
                ] {
                    let r = ui.small_button(text);
                    crate::a11y::name_field(
                        &r,
                        &format!("Add {} variable to {}", &text[2..], c.name),
                    );
                    crate::a11y::author(
                        &r,
                        format!("assets.add-{}.{}", crate::a11y::slug(&text[2..]), c.id),
                    );
                    if r.clicked() {
                        let _ = apply_tab_ops(
                            tab,
                            &[EditOp::CreateVariable {
                                collection: c.id,
                                name: format!("{} {}", &text[2..], c.variables.len() + 1)
                                    .to_lowercase(),
                                kind,
                                value,
                            }],
                            Some("Add variable"),
                            None,
                        );
                    }
                }
                let r = ui.small_button("+ Mode");
                crate::a11y::name_field(&r, &format!("Add mode to {}", c.name));
                crate::a11y::author(&r, format!("assets.add-mode.{}", c.id));
                if r.clicked() {
                    let _ = apply_tab_ops(
                        tab,
                        &[EditOp::AddVariableMode {
                            collection: c.id,
                            name: format!("Mode {}", c.modes.len() + 1),
                        }],
                        Some("Add mode"),
                        None,
                    );
                }
            });
        });
}

fn variable_row(ui: &mut Ui, tab: &mut Tab, index: &Index, c: &CollectionRow, v: &VariableRow) {
    if let Some(n) = crate::editor::text_field(ui, &format!("{} name", v.name), &v.name, 100.0) {
        let _ = apply_tab_ops(
            tab,
            &[EditOp::RenameVariable {
                variable: v.id,
                name: n,
            }],
            Some("Rename variable"),
            None,
        );
    }
    for ((m, mode), value) in c.modes.iter().zip(&v.values) {
        let name = format!("{} in {mode}", v.name);
        let key = format!("var:{}:{m}", v.id);
        let set = |tab: &mut Tab, value: VarValue, coalesce: Option<&str>| {
            let result = apply_tab_ops(
                tab,
                &[EditOp::SetVariableValue {
                    variable: v.id,
                    mode: *m,
                    value,
                }],
                Some("Set variable"),
                coalesce,
            );
            crate::editor::record_tab_error(tab, result);
        };
        ui.horizontal(|ui| {
            let alias = value.as_ref().and_then(|value| value.get("alias"));
            if alias.is_none()
                && let Some(value) =
                    variable_literal_cell(ui, v.kind, (*m, v.id), &name, value.as_ref())
            {
                set(tab, value, Some(&key));
            }
            if let Some(value) = alias_menu(ui, tab, index, (v.id, *m), v.kind, &name, alias) {
                set(tab, value, None);
            }
        });
    }
    scope_menu(ui, tab, v.id);
    code_syntax_fields(ui, tab, v.id);
    if crate::editor::button(ui, "−", &format!("Delete {}", v.name)).clicked() {
        let _ = apply_tab_ops(
            tab,
            &[EditOp::DeleteVariable { variable: v.id }],
            Some("Delete variable"),
            None,
        );
    }
}

/// The variable's scopes as checkboxes. A field outside them cannot be bound to it; unchecking
/// the last scope gives every field back.
fn scope_menu(ui: &mut Ui, tab: &mut Tab, variable: Guid) {
    let current = tab.doc.node(variable).map(scopes_of).unwrap_or_default();
    ui.menu_button("Scopes", |ui| {
        for scope in VarScope::ALL {
            let mut on = current.contains(&scope);
            if ui.checkbox(&mut on, format!("{scope:?}")).changed() {
                let mut next: Vec<VarScope> = current
                    .iter()
                    .copied()
                    .filter(|s| *s != VarScope::AllScopes && *s != scope)
                    .collect();
                if on && scope == VarScope::AllScopes {
                    next = vec![VarScope::AllScopes];
                } else if on {
                    next.push(scope);
                }
                if next.is_empty() {
                    next = vec![VarScope::AllScopes];
                }
                let result = apply_tab_ops(
                    tab,
                    &[EditOp::SetVariableScopes {
                        variable,
                        scopes: next,
                    }],
                    Some("Variable scopes"),
                    None,
                );
                crate::editor::record_tab_error(tab, result);
            }
        }
    });
}

/// The variable's code syntax on each platform; an empty field removes that platform's.
fn code_syntax_fields(ui: &mut Ui, tab: &mut Tab, variable: Guid) {
    let Some(node) = tab.doc.node(variable) else {
        return;
    };
    let values: Vec<(CodePlatform, &str, String)> = [
        (CodePlatform::Web, "Web"),
        (CodePlatform::Android, "Android"),
        (CodePlatform::Ios, "iOS"),
    ]
    .map(|(platform, label)| {
        (
            platform,
            label,
            code_syntax_of(node, platform).unwrap_or_default(),
        )
    })
    .into_iter()
    .collect();
    for (platform, label, current) in values {
        if let Some(text) =
            crate::editor::text_field(ui, &format!("{label} code syntax"), &current, 140.0)
        {
            let value = (!text.trim().is_empty()).then_some(text);
            let result = apply_tab_ops(
                tab,
                &[EditOp::SetVariableCodeSyntax {
                    variable,
                    platform,
                    value,
                }],
                Some("Code syntax"),
                None,
            );
            crate::editor::record_tab_error(tab, result);
        }
    }
}

fn alias_menu(
    ui: &mut Ui,
    tab: &mut Tab,
    index: &Index,
    (source, mode): (Guid, Guid),
    kind: Option<VarType>,
    name: &str,
    alias: Option<&Val>,
) -> Option<VarValue> {
    let current = alias
        .and_then(|value| value.get("guid"))
        .and_then(Val::as_guid);
    let label = match alias {
        Some(_) => format!(
            "→ {}",
            current
                .and_then(|id| tab.doc.node(id))
                .map_or("?", |node| &node.name)
        ),
        None => "↗".into(),
    };
    let Some(kind) = kind else {
        if alias.is_some() {
            ui.label(label);
        }
        return None;
    };
    let mut selected = None;
    let menu = egui::ComboBox::from_id_salt(("variable-alias", source, mode))
        .selected_text(label)
        .width(44.0)
        .height(240.0)
        .show_ui(ui, |ui| {
            if let Some(alias) = alias {
                let resolved =
                    Tokens::new(&tab.doc).resolve(&alias_data(alias.clone()), Some(mode));
                if ui
                    .add_enabled(resolved.is_some(), egui::Button::new("Use literal value"))
                    .clicked()
                {
                    selected = Some(VarValue::UseResolved);
                    ui.close();
                    return;
                }
            }
            let mut candidates = index
                .variables_of_kind(kind)
                .filter(|(id, _)| *id != source)
                .peekable();
            if candidates.peek().is_none() {
                ui.label("No compatible variables");
            }
            for (id, label) in candidates {
                if ui.selectable_label(current == Some(id), label).clicked() {
                    if current != Some(id) {
                        selected = Some(VarValue::Alias(id));
                    }
                    ui.close();
                }
            }
        });
    let accessible_name = format!("Alias for {name}");
    crate::a11y::name_field(&menu.response, &accessible_name);
    crate::a11y::author(&menu.response, format!("assets.alias.{source}.{mode}"));
    menu.response.on_hover_text(accessible_name);
    if let Some(VarValue::Alias(target)) = selected {
        let reference =
            figstudio_fig::Val::Obj(figstudio_fig::Obj::from([("guid", target.to_val())]));
        if Tokens::new(&tab.doc)
            .resolve_excluding(&alias_data(reference), mode, source)
            .is_none()
        {
            tab.pending_edit_error =
                Some("This alias would be circular or has no resolved value".into());
            return None;
        }
    }
    selected
}

fn alias_data(reference: Val) -> Val {
    use figstudio_fig::Obj;
    Val::Obj(Obj::from([(
        "value",
        Val::Obj(Obj::from([("alias", reference)])),
    )]))
}

fn variable_literal_cell(
    ui: &mut Ui,
    kind: Option<VarType>,
    (mode, id): (Guid, Guid),
    name: &str,
    value: Option<&Val>,
) -> Option<VarValue> {
    match kind {
        Some(VarType::Color) => {
            let [r, g, b, a] = crate::editor::rgba_of(
                value.and_then(|x| x.get("colorValue")),
                value
                    .and_then(|x| x.path(&["colorValue", "a"]))
                    .and_then(Val::as_f32)
                    .map_or(1.0, f64::from),
            );
            let mut col = Color32::from_rgba_unmultiplied(r, g, b, a);
            let resp = egui::color_picker::color_edit_button_srgba(
                ui,
                &mut col,
                egui::color_picker::Alpha::OnlyBlend,
            );
            crate::a11y::name_field(&resp, name);
            crate::a11y::author(&resp, format!("assets.var.{id}.{mode}"));
            resp.changed().then(|| VarValue::Color(hex_with_alpha(col)))
        }
        Some(VarType::Number) => {
            let current = value.and_then(|x| x.num("floatValue")).map(f64::from);
            // A table cell: the field is as wide as its number, not the table.
            ui.allocate_ui(egui::vec2(84.0, 28.0), |ui| {
                crate::editor::num_field(ui, "#", name, current, 0.1, 48.0)
            })
            .inner
            .map(VarValue::Number)
        }
        Some(VarType::String) => {
            let current = value.and_then(|x| x.text("textValue")).unwrap_or("");
            crate::editor::text_field(ui, name, current, 80.0).map(VarValue::String)
        }
        Some(VarType::Bool) => {
            let mut value = value.and_then(|x| x.flag("boolValue")).unwrap_or(false);
            let resp = ui.checkbox(&mut value, "");
            crate::a11y::name_field(&resp, name);
            crate::a11y::author(&resp, format!("assets.var.{id}.{mode}"));
            resp.changed().then_some(VarValue::Bool(value))
        }
        None => {
            ui.label("—");
            None
        }
    }
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
