//! Editing a text layer in place: typing (and IME commits), deleting, the caret keys, select
//! all and the clipboard. Plain layers use `SpliceText`; instance text uses a character override.
//! A typing run is one undo step.

use egui::{Event, Key};
use figstudio_fig::Guid;
use figstudio_fig::edit::EditOp;
use unicode_segmentation::UnicodeSegmentation;

use crate::tab::Tab;
use crate::text_select::{self, Selection};

/// The active text selection, including a resolved text layer within a selected instance.
pub(crate) fn editing(tab: &Tab) -> Option<Selection> {
    let sel = tab.text_select?;
    let outer = tab.inner.as_ref().map_or(sel.node, |path| path.instance());
    let editable =
        tab.selection == Some(outer) && tab.doc.node(sel.node).is_some_and(|n| n.kind == "TEXT");
    editable.then_some(sel)
}

/// The input method's uncommitted text (macOS draws none itself), shown at the caret.
pub(crate) fn preedit(ctx: &egui::Context) -> String {
    ctx.data(|d| d.get_temp(egui::Id::new("canvas-text-preedit")))
        .unwrap_or_default()
}

fn track_preedit(ctx: &egui::Context, editing: bool) {
    let latest = ctx.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => Some(text.clone()),
            Event::Ime(_) => Some(String::new()),
            _ => None,
        })
    });
    if latest.is_some() || !editing {
        let text = if editing {
            latest.unwrap_or_default()
        } else {
            String::new()
        };
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("canvas-text-preedit"), text));
    }
}

/// Takes this frame's text keys before the app's shortcuts see them (Backspace would delete
/// the layer, ⌘V would paste layers). Returns whether text was being edited.
pub(crate) fn keys(ctx: &egui::Context, tab: &mut Tab) -> bool {
    track_preedit(ctx, editing(tab).is_some());
    if editing(tab).is_none() || ctx.egui_wants_keyboard_input() {
        return false;
    }
    let taken: Vec<Event> = ctx.input_mut(|i| {
        let mut taken = Vec::new();
        i.events.retain(|e| {
            let ours = match e {
                Event::Text(_) | Event::Paste(_) | Event::Copy | Event::Cut => true,
                Event::Ime(egui::ImeEvent::Commit(_)) => true,
                Event::Key {
                    key: Key::Enter,
                    modifiers,
                    ..
                } if tab.inner.is_some() && modifiers.shift => false,
                // Every plain key (letters would pick tools); with ⌘/Ctrl only the text's own.
                Event::Key { key, modifiers, .. } => {
                    !modifiers.command
                        || matches!(
                            key,
                            Key::A
                                | Key::ArrowLeft
                                | Key::ArrowRight
                                | Key::ArrowUp
                                | Key::ArrowDown
                        )
                }
                _ => false,
            };
            if ours {
                taken.push(e.clone());
            }
            !ours
        });
        taken
    });
    for e in taken {
        apply(ctx, tab, &e);
    }
    true
}

fn apply(ctx: &egui::Context, tab: &mut Tab, e: &Event) {
    let Some(sel) = editing(tab) else { return };
    let Some((_, _, data)) = tab.text_layout().filter(|(id, _, _)| *id == sel.node) else {
        return;
    };
    let text = text_select::characters(&data).to_string();
    let sel = sel.bounded(&text);
    let (lo, hi) = (sel.anchor.min(sel.head), sel.anchor.max(sel.head));
    let set = |tab: &mut Tab, anchor: usize, head: usize| {
        tab.text_select = Some(Selection {
            anchor,
            head,
            ..sel
        });
    };
    match e {
        Event::Text(t) | Event::Paste(t) | Event::Ime(egui::ImeEvent::Commit(t)) => {
            replace(tab, sel.node, &text, lo, hi, t);
        }
        Event::Copy | Event::Cut => {
            if lo < hi {
                ctx.copy_text(text_select::range_text(&text, lo, hi).to_string());
                if matches!(e, Event::Cut) {
                    replace(tab, sel.node, &text, lo, hi, "");
                }
            }
        }
        Event::Key {
            key,
            pressed: true,
            modifiers: m,
            ..
        } => {
            let prev = |i: usize| text[..i].char_indices().next_back().map_or(0, |(p, _)| p);
            let next = |i: usize| text[i..].chars().next().map_or(i, |c| i + c.len_utf8());
            if !matches!(key, Key::Backspace | Key::Delete | Key::Enter) {
                tab.history.seal_coalesce();
            }
            match key {
                Key::Escape => tab.text_select = None,
                Key::Enter => replace(tab, sel.node, &text, lo, hi, "\n"),
                Key::Backspace if lo < hi => replace(tab, sel.node, &text, lo, hi, ""),
                Key::Backspace if lo > 0 => replace(tab, sel.node, &text, prev(lo), lo, ""),
                Key::Delete if lo < hi => replace(tab, sel.node, &text, lo, hi, ""),
                Key::Delete if hi < text.len() => replace(tab, sel.node, &text, hi, next(hi), ""),
                Key::A if m.command => set(tab, 0, text.len()),
                Key::ArrowLeft
                | Key::ArrowRight
                | Key::ArrowUp
                | Key::ArrowDown
                | Key::Home
                | Key::End => {
                    let word = if ctx.os().is_mac() { m.alt } else { m.ctrl };
                    let to = match key {
                        // Collapsing a range goes to its edge.
                        Key::ArrowLeft if lo < hi && !m.shift => lo,
                        Key::ArrowRight if lo < hi && !m.shift => hi,
                        Key::ArrowLeft if word => text
                            .unicode_word_indices()
                            .take_while(|&(start, _)| start < sel.head)
                            .last()
                            .map_or(0, |(start, _)| start),
                        Key::ArrowRight if word => text
                            .unicode_word_indices()
                            .map(|(start, word)| start + word.len())
                            .find(|&end| end > sel.head)
                            .unwrap_or(text.len()),
                        Key::ArrowLeft if m.command => {
                            text_select::line_edge(&data, sel.head, false)
                        }
                        Key::ArrowRight if m.command => {
                            text_select::line_edge(&data, sel.head, true)
                        }
                        Key::Home => text_select::line_edge(&data, sel.head, false),
                        Key::End => text_select::line_edge(&data, sel.head, true),
                        Key::ArrowLeft => prev(sel.head),
                        Key::ArrowRight => next(sel.head),
                        _ => vertical(&data, &text, sel.head, *key == Key::ArrowDown),
                    };
                    if m.shift {
                        set(tab, sel.anchor, to);
                    } else {
                        set(tab, to, to);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// The caret one line up or down at the same x; past the first or last line, the text's
/// start or end.
fn vertical(data: &figstudio_fig::Val, text: &str, head: usize, down: bool) -> usize {
    let Some((x, top, bottom)) = text_select::caret(data, head) else {
        return head;
    };
    let h = bottom - top;
    let y = if down {
        bottom + h * 0.5
    } else {
        top - h * 0.5
    };
    match text_select::char_at(data, x, y) {
        Some((i, _)) if i != head => i,
        _ if down => text.len(),
        _ => 0,
    }
}

/// Replaces bytes `lo..hi` of `text` with `insert` and puts the caret after it.
fn replace(tab: &mut Tab, id: Guid, text: &str, lo: usize, hi: usize, insert: &str) {
    let lo = text.floor_char_boundary(lo.min(text.len()));
    let hi = text.floor_char_boundary(hi.min(text.len())).max(lo);
    if lo == hi && insert.is_empty() {
        return;
    }
    let (op, key) = if let Some(path) = &tab.inner {
        let mut characters = text.to_owned();
        characters.replace_range(lo..hi, insert);
        (
            EditOp::SetInstanceOverride {
                instance: path.instance(),
                override_path: path.keys().to_vec(),
                characters: Some(characters),
                visible: None,
                fill_hex: None,
                opacity: None,
                fields: None,
            },
            format!("text:{path}"),
        )
    } else {
        (
            EditOp::SpliceText {
                target: id,
                utf16_start: text[..lo].encode_utf16().count(),
                utf16_delete_len: text[lo..hi].encode_utf16().count(),
                insert: insert.to_string(),
            },
            format!("text:{id}"),
        )
    };
    // Each target, including each path within an instance, has its own typing run.
    if crate::editor::apply_tab_ops(tab, &[op], Some("Edit text"), Some(&key)).is_ok() {
        let caret = lo + insert.len();
        tab.text_select = Some(Selection {
            node: id,
            anchor: caret,
            head: caret,
        });
    }
}

/// The distinct run overrides in a UTF-16 range. Unstyled or unresolved runs yield `None`.
pub(crate) fn range_styles(
    data: &figstudio_fig::Val,
    start: usize,
    end: usize,
) -> impl Iterator<Item = Option<&figstudio_fig::Val>> {
    use figstudio_fig::Val;

    let ids = data
        .path(&["textData", "characterStyleIDs"])
        .map_or(&[][..], Val::items);
    let table = data
        .path(&["textData", "styleOverrideTable"])
        .map_or(&[][..], Val::items);
    let mut seen = std::collections::HashSet::new();
    ids[start.min(ids.len())..end.min(ids.len())]
        .iter()
        .map(|v| v.as_u32().unwrap_or(0))
        .chain((end > ids.len()).then_some(0))
        .filter(move |id| seen.insert(*id))
        .map(move |id| {
            table
                .iter()
                .find(|entry| id != 0 && entry.get("styleID").and_then(Val::as_u32) == Some(id))
        })
}

/// The range being edited in UTF-16 units, for styling part of the text from the panel.
pub(crate) fn utf16_range(tab: &Tab) -> Option<(Guid, usize, usize)> {
    // Instance editing supports character overrides. Run styling applies to plain text layers.
    if tab.inner.is_some() {
        return None;
    }
    let sel = editing(tab)?;
    let (lo, hi) = (sel.anchor.min(sel.head), sel.anchor.max(sel.head));
    if lo == hi {
        return None;
    }
    let text = text_select::characters(&tab.doc.node(sel.node)?.data);
    let at = |i: usize| {
        text[..text.floor_char_boundary(i.min(text.len()))]
            .encode_utf16()
            .count()
    };
    Some((sel.node, at(lo), at(hi)))
}

#[cfg(test)]
#[path = "text_edit_tests.rs"]
mod tests;
