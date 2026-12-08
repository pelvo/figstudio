//! Two-way Figma canvas clipboard (`text/html` `figmeta` + `fig-kiwi` container).
//!
//! Supports copying any selection of nodes out of `figstudio` so it pastes straight into
//! Figma (`⌘V` or `⌘⌥A` + `⌘⇧R`), and pasting Figma clipboard HTML or raw `fig-kiwi` bytes
//! into an open [`Document`] as an undoable [`Txn`](crate::edit::Txn).

mod export;
mod html;
mod paste;
mod remap;
mod reuse;

use std::collections::HashSet;

use crate::{Document, Guid, Node, Obj, Val};

pub use export::encode_subset_kiwi;
pub use html::{
    ClipboardPayload, FigMeta, LazyImageReader, decode_clipboard_html, encode_clipboard_html,
    encode_clipboard_html_with_reader, has_clipboard_envelope,
};
pub(crate) use paste::duplicate_subtree_in_doc;
pub use paste::paste_kiwi_into;
pub(crate) use paste::paste_kiwi_into_with;

fn collect_subtree_preorder(
    doc: &Document,
    root: Guid,
    seen: &mut HashSet<Guid>,
    out: &mut Vec<Guid>,
) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        out.push(id);
        for &child in doc.children(id).iter().rev() {
            stack.push(child);
        }
    }
}

fn collect_subtree_set(doc: &Document, root: Guid, set: &mut HashSet<Guid>) {
    let mut dummy = Vec::new();
    collect_subtree_preorder(doc, root, set, &mut dummy);
}

fn explicit_override_key(node: &Node) -> Option<Guid> {
    node.data.get("overrideKey").and_then(Val::as_guid)
}

fn enclosing_symbol_ancestor(doc: &Document, start: Guid) -> Option<&Node> {
    let mut cur = doc.node(start)?.parent;
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let node = doc.node(id)?;
        if node.kind == "SYMBOL" {
            return Some(node);
        }
        cur = node.parent;
    }
    None
}

fn stub_symbol_node(id: Guid) -> Option<Node> {
    let mut obj = Obj::new();
    obj.insert("guid", id.to_val());
    obj.insert("type", Val::Enum(crate::intern("SYMBOL")));
    Node::from_data(Val::Obj(obj))
}
