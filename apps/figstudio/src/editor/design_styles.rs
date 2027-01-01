//! Styles on a Design card. The card's style button lists the document's styles of its kind
//! and creates, renames, updates from the selection and deletes them. A bound card names its
//! style with Detach and dims its own fields. The engine makes each change (the style `EditOp`s)
//! and carries a style's edits to the layers bound to it.
use std::cell::RefCell;
use std::sync::Arc;

use egui::{Color32, Id, Rect, RichText, Sense, TextEdit, Ui, WidgetInfo, WidgetType, vec2};
use figstudio_fig::edit::{EditOp, PaintSpec, StyleKind as EditStyleKind};
use figstudio_fig::tokens::{StyleKind, Tokens};
use figstudio_fig::{Document, Guid, Val};

use crate::icons::{self, Icon};
use crate::tab::Tab;
use crate::theme;

use super::apply_tab_ops_ui;
use super::design_gradient::spec_for;

/// The style slot a card binds: fill and stroke bind paint styles, and each other kind its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Slot {
    Fill,
    Stroke,
    Text,
    Effect,
    Grid,
}

impl Slot {
    /// The slot name `EditOp::BindStyle` takes.
    fn engine(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Stroke => "stroke",
            Self::Text => "text",
            Self::Effect => "effect",
            Self::Grid => "grid",
        }
    }

    /// The layer field that refers to the style, and the legacy field the engine also reads.
    fn fields(self) -> (&'static str, &'static str) {
        match self {
            Self::Fill => ("styleIdForFill", "inheritFillStyleID"),
            Self::Stroke => ("styleIdForStrokeFill", "inheritFillStyleIDForStroke"),
            Self::Text => ("styleIdForText", "inheritTextStyleID"),
            Self::Effect => ("styleIdForEffect", "inheritEffectStyleID"),
            Self::Grid => ("styleIdForGrid", "inheritGridStyleID"),
        }
    }

    /// Whether a document style of `kind` can be bound to this slot.
    fn lists(self, kind: &StyleKind) -> bool {
        match self {
            Self::Fill | Self::Stroke => matches!(kind, StyleKind::Fill | StyleKind::Stroke),
            Self::Text => matches!(kind, StyleKind::Text),
            Self::Effect => matches!(kind, StyleKind::Effect),
            Self::Grid => matches!(kind, StyleKind::Grid),
        }
    }

    /// The kind of a style made from this slot.
    fn style_kind(self) -> EditStyleKind {
        match self {
            Self::Fill | Self::Stroke => EditStyleKind::Paint,
            Self::Text => EditStyleKind::Text,
            Self::Effect => EditStyleKind::Effect,
            Self::Grid => EditStyleKind::Grid,
        }
    }

    /// The card's title, as its style button names it.
    fn title(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::Stroke => "Stroke",
            Self::Text => "Text",
            Self::Effect => "Effects",
            Self::Grid => "Layout grid",
        }
    }
}

/// What a card's layers say about its style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bound {
    Unbound,
    Style(Guid),
    /// The layers differ, so the style name is blank.
    Mixed,
}

/// The style a layer's slot refers to, from its reference field or the legacy one.
fn style_of(data: &Val, slot: Slot) -> Option<Guid> {
    let (field, legacy) = slot.fields();
    data.get(field)
        .and_then(|v| v.get("guid").and_then(Val::as_guid).or_else(|| v.as_guid()))
        .or_else(|| data.get(legacy).and_then(Val::as_guid))
}

/// A style the popover lists.
struct StyleEntry {
    id: Guid,
    name: String,
    swatch: Option<Color32>,
}

/// What a card's style controls asked for. The card's caller applies it with [`apply`].
#[derive(Clone, Debug, PartialEq)]
pub(super) enum StyleAction {
    Bind(Guid),
    Detach,
    Create(String),
    Rename { style: Guid, name: String },
    Update(Guid),
    Delete(Guid),
}

/// The card's style state, read from its layers when the card is drawn.
pub(super) struct StyleCard {
    doc: Arc<Document>,
    ids: Vec<Guid>,
    slot: Slot,
    bound: Bound,
    picked: RefCell<Option<StyleAction>>,
}

impl StyleCard {
    /// The state of a card over `ids`. An empty `ids` gives a card with no style controls.
    pub(super) fn new(tab: &Tab, ids: &[Guid], slot: Slot) -> Self {
        let refs: Vec<Option<Guid>> = ids
            .iter()
            .filter_map(|id| tab.doc.node(*id))
            .map(|n| style_of(&n.data, slot))
            .collect();
        let bound = match refs.first() {
            Some(&first) if refs.iter().all(|r| *r == first) => {
                first.map_or(Bound::Unbound, Bound::Style)
            }
            Some(_) => Bound::Mixed,
            None => Bound::Unbound,
        };
        Self {
            doc: tab.doc.clone(),
            ids: ids.to_vec(),
            slot,
            bound,
            picked: RefCell::new(None),
        }
    }

    /// Whether every layer uses one style, so the card's own values come from it: the card
    /// then has no `+`.
    pub(super) fn locked(&self) -> bool {
        matches!(self.bound, Bound::Style(_))
    }

    /// The action picked this frame, if any.
    pub(super) fn take(&self) -> Option<StyleAction> {
        self.picked.take()
    }

    fn pick(&self, action: StyleAction) {
        *self.picked.borrow_mut() = Some(action);
    }

    fn name_of(&self, style: Guid) -> String {
        self.doc
            .node(style)
            .map(|n| n.name.clone())
            .unwrap_or_default()
    }

    /// The document's styles this slot can bind, by name.
    fn styles(&self) -> Vec<StyleEntry> {
        let mut list: Vec<StyleEntry> = Tokens::new(&self.doc)
            .styles()
            .filter(|s| self.slot.lists(&s.kind))
            .map(|s| StyleEntry {
                id: s.id,
                name: s.name.clone(),
                swatch: match self.slot {
                    Slot::Fill | Slot::Stroke => crate::assets::style_swatch(s),
                    _ => None,
                },
            })
            .collect();
        list.sort_by_key(|s| s.name.to_lowercase());
        list
    }

    /// The style button at `at`, left of the card's `+`, and its popover while it is open.
    pub(super) fn control(&self, ui: &mut Ui, at: Rect) {
        if self.ids.is_empty() {
            return;
        }
        let label = format!("{} styles", self.slot.title());
        let button = ui
            .put(at, |ui: &mut Ui| {
                icons::raw_button(ui, Icon::Layers, &label, false, 22.0)
            })
            .on_hover_text(&label);
        egui::Popup::from_toggle_button_response(&button)
            .style(theme::menu_style)
            .width(260.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.popover(ui));
    }

    fn popover(&self, ui: &mut Ui) {
        let styles = self.styles();
        if styles.is_empty() {
            ui.label(RichText::new("No styles yet").color(theme::of(ui).text_faint));
        }
        for style in &styles {
            self.style_row(ui, style);
        }
        ui.separator();
        self.create_row(ui);
    }

    fn style_row(&self, ui: &mut Ui, style: &StyleEntry) {
        ui.horizontal(|ui| {
            if let Some(colour) = style.swatch {
                let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter().rect_filled(rect, 2.0, colour);
            }
            if ui.button(style.name.as_str()).clicked() {
                self.pick(StyleAction::Bind(style.id));
            }
            // The name field keeps what is typed until the name changes, so a rename that is
            // not yet committed is not lost to a repaint.
            let key = Id::new(("design-style-name", style.id, style.name.as_str()));
            let mut name = ui
                .data(|d| d.get_temp::<String>(key))
                .unwrap_or_else(|| style.name.clone());
            let field = ui.add(TextEdit::singleline(&mut name).desired_width(96.0));
            crate::a11y::name_field(&field, &format!("Rename {}", style.name));
            let typed = name.trim().to_owned();
            if field.lost_focus() && !typed.is_empty() && typed != style.name {
                self.pick(StyleAction::Rename {
                    style: style.id,
                    name: typed,
                });
            }
            ui.data_mut(|d| d.insert_temp(key, name));
            if source(&self.doc, self.slot, &self.ids).is_some()
                && crate::editor::button(
                    ui,
                    "Update",
                    &format!("Update {} from selection", style.name),
                )
                .clicked()
            {
                self.pick(StyleAction::Update(style.id));
            }
            if icons::raw_button(
                ui,
                Icon::Trash,
                &format!("Delete {}", style.name),
                false,
                22.0,
            )
            .clicked()
            {
                self.pick(StyleAction::Delete(style.id));
            }
        });
    }

    fn create_row(&self, ui: &mut Ui) {
        let key = Id::new(("design-style-new", self.slot));
        let mut name = ui.data(|d| d.get_temp::<String>(key)).unwrap_or_default();
        let can_source = source(&self.doc, self.slot, &self.ids).is_some();
        ui.horizontal(|ui| {
            let field = ui.add(TextEdit::singleline(&mut name).desired_width(140.0));
            crate::a11y::name_field(&field, "New style name");
            let typed = name.trim().to_owned();
            let enabled = can_source && !typed.is_empty();
            ui.add_enabled_ui(enabled, |ui| {
                if crate::editor::button(ui, "Create style", "Create style").clicked() {
                    self.pick(StyleAction::Create(typed));
                    name.clear();
                }
            });
        });
        if !can_source {
            ui.label(
                RichText::new("Select one layer to create or update a style from it.")
                    .color(theme::of(ui).text_faint),
            );
        }
        ui.data_mut(|d| d.insert_temp(key, name));
    }

    /// The card's rows. A bound card names its style, offers Detach and dims `raw`, the
    /// card's own fields. A mixed card shows `Mixed` as its style name. Otherwise `raw` is the card.
    pub(super) fn body(&self, ui: &mut Ui, raw: impl FnOnce(&mut Ui)) {
        let p = theme::of(ui);
        match self.bound {
            Bound::Unbound => raw(ui),
            Bound::Style(style) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Style").color(p.text_faint));
                    let name = ui.add(egui::Label::new(self.name_of(style)).truncate());
                    name.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "Style name"));
                    if crate::editor::button(ui, "Detach", "Detach style").clicked() {
                        self.pick(StyleAction::Detach);
                    }
                });
                ui.add_enabled_ui(false, raw);
            }
            Bound::Mixed => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Style").color(p.text_faint));
                    let mixed = ui.label(RichText::new("Mixed").color(p.text_faint));
                    mixed.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Label, true, "Style name Mixed")
                    });
                });
                raw(ui);
            }
        }
    }
}

/// The look a style made from `ids` takes: the one selected layer's. A stroke's paints are
/// read as specs, because the engine copies only a layer's fills into a style. `None` when
/// there is no single layer, or its stroke has no paint a style can hold.
struct Source {
    from_node: Option<Guid>,
    paints: Option<Vec<PaintSpec>>,
}

fn source(doc: &Document, slot: Slot, ids: &[Guid]) -> Option<Source> {
    let [id] = ids else { return None };
    if slot != Slot::Stroke {
        return Some(Source {
            from_node: Some(*id),
            paints: None,
        });
    }
    let list = doc.node(*id)?.data.get("strokePaints")?;
    let paints = list
        .items()
        .iter()
        .map(|p| stroke_spec(&p.clone().into_owned()))
        .collect::<Option<Vec<_>>>()?;
    Some(Source {
        from_node: None,
        paints: Some(paints),
    })
}

/// The spec of a stroke paint a style can hold: a solid or a gradient (not an image).
fn stroke_spec(paint: &Val) -> Option<PaintSpec> {
    let kind = paint.text("type")?;
    let supported = matches!(
        kind,
        "SOLID" | "GRADIENT_LINEAR" | "GRADIENT_RADIAL" | "GRADIENT_ANGULAR" | "GRADIENT_DIAMOND"
    );
    supported.then(|| spec_for(paint, kind))
}

/// Applies a card's picked action to `ids` as one undo step.
pub(super) fn apply(tab: &mut Tab, slot: Slot, ids: &[Guid], action: StyleAction) {
    let (label, ops): (&str, Vec<EditOp>) = match action {
        StyleAction::Bind(style) => ("Apply style", bind_ops(&tab.doc, slot, ids, Some(style))),
        StyleAction::Detach => ("Detach style", bind_ops(&tab.doc, slot, ids, None)),
        StyleAction::Create(name) => (
            "Create style",
            source(&tab.doc, slot, ids)
                .map(|s| EditOp::CreateStyle {
                    kind: slot.style_kind(),
                    name,
                    from_node: s.from_node,
                    paints: s.paints,
                    effects: None,
                })
                .into_iter()
                .collect(),
        ),
        StyleAction::Rename { style, name } => (
            "Rename style",
            vec![EditOp::UpdateStyle {
                style,
                name: Some(name),
                from_node: None,
                paints: None,
                effects: None,
            }],
        ),
        StyleAction::Update(style) => (
            "Update style",
            source(&tab.doc, slot, ids)
                .map(|s| EditOp::UpdateStyle {
                    style,
                    name: None,
                    from_node: s.from_node,
                    paints: s.paints,
                    effects: None,
                })
                .into_iter()
                .collect(),
        ),
        StyleAction::Delete(style) => ("Delete style", vec![EditOp::DeleteStyle { style }]),
    };
    if !ops.is_empty() {
        let _ = apply_tab_ops_ui(tab, &ops, Some(label), None);
    }
}

/// Binds `style` (or detaches, for `None`) on each layer in `ids`. A text style binds text
/// layers only; detaching skips layers that use no style.
fn bind_ops(doc: &Document, slot: Slot, ids: &[Guid], style: Option<Guid>) -> Vec<EditOp> {
    ids.iter()
        .filter_map(|&target| {
            let node = doc.node(target)?;
            let wanted = match style {
                Some(_) => slot != Slot::Text || node.kind == "TEXT",
                None => style_of(&node.data, slot).is_some(),
            };
            wanted.then(|| EditOp::BindStyle {
                target,
                slot: slot.engine().into(),
                style,
            })
        })
        .collect()
}
