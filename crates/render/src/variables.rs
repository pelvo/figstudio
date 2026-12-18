//! Resolve paint styles and paint-variable aliases from an index built once per document.
use figstudio_fig::{
    Document, Guid, Val,
    tokens::{Tokens, Value},
};
use std::borrow::Cow;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Variables {
    tokens: Tokens,
    /// Some value in the document mentions a style reference or a paint variable; when none
    /// does, [`Variables::paints_with_modes`] has nothing to resolve or count and returns at once.
    used: bool,
}

/// Fields whose presence anywhere (nodes or instance overrides) needs [`Variables::paints_with_modes`].
const PAINT_REFERENCES: [&str; 7] = [
    "colorVar",
    "styleOverrideTable",
    "styleIdForFill",
    "styleIdForStrokeFill",
    "inheritFillStyleID",
    "inheritFillStyleIDForStroke",
    "inheritStrokeStyleID",
];

/// Style reference keys (modern first, legacy fallbacks after) and the paint list each replaces.
const STYLED_PAINT_SLOTS: [(&[&str], &str); 2] = [
    (&["styleIdForFill", "inheritFillStyleID"], "fillPaints"),
    (
        &[
            "styleIdForStrokeFill",
            "inheritFillStyleIDForStroke",
            "inheritStrokeStyleID",
        ],
        "strokePaints",
    ),
];

/// Paint lists on a node or style-override entry that can hold bound `colorVar` aliases.
const PAINT_LIST_KEYS: [&str; 3] = ["fillPaints", "strokePaints", "textDecorationFillPaints"];

/// Whether a paint binds a colour variable: its solid `colorVar`, or a `colorVar` on a stop.
fn paint_has_binding(paint: &Val) -> bool {
    paint.get("colorVar").is_some()
        || paint
            .get("stopsVar")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .any(|stop| stop.get("colorVar").is_some())
}

/// Containers whose `styleOverrideTable` entries carry per-region or per-run paint overrides.
const OVERRIDE_TABLE_CONTAINERS: [&str; 2] = ["vectorData", "textData"];

/// True when `value` or anything nested in it has one of [`PAINT_REFERENCES`]. Fields still
/// encoded are looked into only with `open_lazy` (it decodes them).
fn mentions_paint_reference(value: &Val, open_lazy: bool) -> bool {
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Val::Obj(o) => {
                if o.keys().any(|k| PAINT_REFERENCES.contains(&k)) {
                    return true;
                }
                if open_lazy {
                    stack.extend(o.values());
                } else {
                    stack.extend(o.values_decoded());
                }
            }
            Val::Arr(items) => stack.extend(items),
            Val::Shared(inner) => stack.push(inner),
            Val::Lazy(_) if open_lazy => stack.push(v.view()),
            _ => {}
        }
    }
    false
}

impl Variables {
    pub fn new(doc: &Document) -> Self {
        Self {
            // The decoded fields first: most documents mention a style there, and the heavy
            // still-encoded ones are decoded only when nothing else does.
            // shortcut: a document whose only references sit in instance overrides (kept
            // encoded) decodes every lazy field here; none of the fixtures or two large real
            // files does. If one shows up, add a middle pass that opens only the overrides.
            used: [false, true].into_iter().any(|open| {
                doc.nodes
                    .iter()
                    .any(|n| mentions_paint_reference(&n.data, open))
            }),
            tokens: Tokens::new(doc),
        }
    }

    pub(crate) fn tokens(&self) -> &Tokens {
        &self.tokens
    }

    pub fn color_in_modes(
        &self,
        data: &Val,
        active_modes: &HashMap<Guid, Guid>,
        depth: usize,
    ) -> Option<Val> {
        let mode = if active_modes.is_empty() {
            None
        } else {
            data.path(&["value", "alias"])
                .and_then(|alias| self.tokens.variable(alias))
                .and_then(|var| var.collection)
                .and_then(|col| active_modes.get(&col).copied())
        };
        match self.tokens.resolve_at(data, mode, depth) {
            Some(Value::Color(color)) => Some(color),
            _ => None,
        }
    }

    /// Attached styles supply paints; detached or missing styles keep stored paints.
    fn style(&self, reference: &Val) -> Option<&Val> {
        self.tokens.style(reference)?.paints.as_ref()
    }

    /// Whether `scope` has an attached paint style that differs from its cached paints or any
    /// paint with a bound `colorVar` alias.
    fn scope_needs_resolution(&self, scope: &Val) -> bool {
        let has_style_update = STYLED_PAINT_SLOTS.iter().any(|&(style_keys, paint_key)| {
            style_keys
                .iter()
                .find_map(|k| scope.get(k))
                .and_then(|reference| self.style(reference))
                .is_some_and(|paints| scope.get(paint_key) != Some(paints))
        });
        if has_style_update {
            return true;
        }
        PAINT_LIST_KEYS.iter().any(|key| {
            scope
                .get(key)
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .any(paint_has_binding)
        })
    }

    /// Writes each bound stop's colour (its `stopsVar` entry's `colorVar`, resolved in the active
    /// modes) into the paint's `stops`, which is what the renderer draws. Returns the number of
    /// unresolved aliases.
    fn resolve_stop_colors(&self, paint: &mut Val, active_modes: &HashMap<Guid, Guid>) -> usize {
        let bound: Vec<(usize, Option<Val>)> = paint
            .get("stopsVar")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter_map(|(k, entry)| {
                let variable = entry.get("colorVar")?;
                Some((k, self.color_in_modes(variable, active_modes, 0)))
            })
            .collect();
        let Some(Val::Arr(stops)) = paint.get_mut("stops") else {
            return 0;
        };
        let mut unresolved = 0;
        for (k, color) in bound {
            let Some(stop) = stops.get_mut(k) else {
                continue;
            };
            match color {
                Some(mut color) => {
                    // The stop's own alpha stays, as the paint's does for a solid `colorVar`.
                    if let Some(alpha) = stop.get("color").and_then(|c| c.get("a")).cloned() {
                        color.set("a", alpha);
                    }
                    stop.set("color", color);
                }
                None => unresolved += 1,
            }
        }
        unresolved
    }

    /// Resolves attached paint styles and bound `colorVar` aliases on a single node or
    /// `styleOverrideTable` entry, returning the number of unresolved `colorVar` aliases.
    fn resolve_scope(&self, scope: &mut Val, active_modes: &HashMap<Guid, Guid>) -> usize {
        // An attached style is the source of truth; the stored paints are a cache that can be
        // stale after the style changed (or absent on a text style-override run).
        for &(style_keys, paint_key) in &STYLED_PAINT_SLOTS {
            let Some(paints) = style_keys
                .iter()
                .find_map(|k| scope.get(k))
                .and_then(|reference| self.style(reference))
            else {
                continue;
            };
            if scope.get(paint_key) != Some(paints) {
                scope.set(paint_key, paints.clone());
            }
        }

        let mut unresolved = 0;
        for key in PAINT_LIST_KEYS {
            let has_var = scope
                .get(key)
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .any(paint_has_binding);
            if !has_var {
                continue;
            }
            let Some(Val::Arr(paints)) = scope.get_mut(key) else {
                continue;
            };
            for paint in paints {
                if let Some(variable) = paint.get("colorVar") {
                    if let Some(mut color) = self.color_in_modes(variable, active_modes, 0) {
                        // A bound variable gives the colour; its alpha is already in the paint's
                        // opacity, as Figma stores it, so the stored alpha stays (else it counts twice).
                        if let Some(alpha) = paint.get("color").and_then(|c| c.get("a")).cloned() {
                            color.set("a", alpha);
                        }
                        paint.set("color", color);
                    } else {
                        unresolved += 1;
                    }
                }
                unresolved += self.resolve_stop_colors(paint, active_modes);
            }
        }
        unresolved
    }

    pub fn paints_with_modes<'a>(
        &self,
        data: &'a Val,
        active_modes: &HashMap<Guid, Guid>,
    ) -> (Cow<'a, Val>, usize) {
        if !self.used {
            return (Cow::Borrowed(data), 0);
        }
        let top_needs = self.scope_needs_resolution(data);
        let table_needs = OVERRIDE_TABLE_CONTAINERS.map(|container| {
            data.path(&[container, "styleOverrideTable"])
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .any(|entry| self.scope_needs_resolution(entry))
        });
        if !top_needs && !table_needs.into_iter().any(|needed| needed) {
            return (Cow::Borrowed(data), 0);
        }
        let mut data = data.clone();
        let mut unresolved = if top_needs {
            self.resolve_scope(&mut data, active_modes)
        } else {
            0
        };
        // Resolve vector and text style-override entries too, because those replace node paints.
        // Non-recursive: styleOverrideTable entries cannot carry nested override tables.
        for (container, needed) in OVERRIDE_TABLE_CONTAINERS.into_iter().zip(table_needs) {
            if !needed {
                continue;
            }
            if let Some(Val::Arr(styles)) = data
                .get_mut(container)
                .and_then(|v| v.get_mut("styleOverrideTable"))
            {
                for style in styles {
                    if self.scope_needs_resolution(style) {
                        unresolved += self.resolve_scope(style, active_modes);
                    }
                }
            }
        }
        (Cow::Owned(data), unresolved)
    }
}

#[cfg(test)]
#[path = "variables_tests.rs"]
mod tests;
