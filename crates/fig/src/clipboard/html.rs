//! HTML clipboard container (`figmeta` + `fig-kiwi` + `figstudio-images`) encode/decode.

use std::borrow::Cow;
use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use html5ever::tendril::{StrTendril, TendrilSink as _};
use html5ever::tokenizer::TokenizerOpts;
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilderOpts, TreeSink};
use html5ever::{Attribute, ParseOpts, QualName};
use serde::{Deserialize, Serialize};

use crate::{Document, FigError, Guid, Node, Val};

use super::export::encode_subset;

const IMAGES_START: &str = "<!--(figstudio-images)";
const IMAGES_END: &str = "(/figstudio-images)-->";

/// Metadata carried in `<!--(figmeta)...(/figmeta)-->`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FigMeta {
    #[serde(rename = "fileKey", default)]
    pub file_key: String,
    #[serde(rename = "pasteID", default)]
    pub paste_id: i32,
    #[serde(rename = "dataType", default = "default_data_type")]
    pub data_type: String,
}

fn default_data_type() -> String {
    "scene".into()
}

/// Decoded Figma clipboard payload (`figmeta` JSON + raw `fig-kiwi` binary).
#[derive(Clone, Debug)]
pub struct ClipboardPayload {
    pub meta: FigMeta,
    pub kiwi_bytes: Vec<u8>,
    /// Image bytes by lowercase SHA-1 hex, from figstudio's own `(figstudio-images)` span.
    /// Figma's clipboard carries only hashes, so this is empty for a paste from Figma.
    pub images: Vec<(String, Vec<u8>)>,
}

/// Reads a lazily opened archive image entry (`images/<sha1>`), returning `None` if unavailable.
pub type LazyImageReader<'a> = &'a dyn Fn(&crate::archive::Entry) -> Option<Vec<u8>>;

type LazyResultReader<'a> = &'a mut dyn FnMut(&crate::archive::Entry) -> Result<Vec<u8>, FigError>;

/// Image bytes referenced by `nodes`, by lowercase SHA-1 hex, read from `doc.images` or (for
/// a lazily opened document) via `lazy_reader`.
///
/// Known lazy assets (`doc.lazy_images`) propagate an error when `lazy_reader` is missing or
/// cannot read them, rather than silently dropping assets. Hashes present in neither `doc.images`
/// nor `doc.lazy_images` (undeclared/unembedded Figma assets) are omitted without fabricating
/// bytes.
fn referenced_images(
    doc: &Document,
    nodes: &[Node],
    mut lazy_reader: Option<LazyResultReader<'_>>,
) -> Result<Vec<(String, Vec<u8>)>, FigError> {
    let mut hashes: Vec<String> = Vec::new();
    let mut stack: Vec<&Val> = nodes.iter().map(|n| &n.data).collect();
    while let Some(v) = stack.pop() {
        match v.view() {
            Val::Obj(o) => {
                if let Some(h) = o.get("hash").and_then(Val::as_bytes)
                    && h.len() == 20
                {
                    let h = hex::encode(h);
                    if !hashes.contains(&h) {
                        hashes.push(h);
                    }
                }
                stack.extend(o.values());
            }
            Val::Arr(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for h in hashes {
        if let Some(b) = doc.images.get(&h) {
            out.push((h, b.clone()));
            continue;
        }
        let Some(entry) = doc.lazy_images.get(&h) else {
            continue;
        };
        let Some(reader) = lazy_reader.as_deref_mut() else {
            return Err(FigError::malformed(format!(
                "cannot copy lazy image {h} without an image source"
            )));
        };
        let bytes = reader(entry)?;
        entry.verify_decoded(&bytes)?;
        out.push((h, bytes));
    }
    Ok(out)
}

/// Encodes `roots` into the exact `text/html` clipboard string Figma reads on `⌘V` / `⌘⇧R`.
///
/// The bytes of referenced images go in an extra `(figstudio-images)` span (Figma ignores it)
/// so a paste into another figstudio document keeps them. `lazy_source` is the file a lazily
/// opened `doc` reads its images from.
pub fn encode_clipboard_html(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: Option<&str>,
    lazy_source: Option<&std::path::Path>,
) -> Result<String, FigError> {
    let mut lazy_file: Option<std::fs::File> = None;
    let html = {
        let mut read_from_disk = |entry: &crate::archive::Entry| -> Result<Vec<u8>, FigError> {
            let path = lazy_source.ok_or_else(|| {
                FigError::malformed("cannot copy lazy image without a source file")
            })?;
            let file = match lazy_file.as_mut() {
                Some(file) => file,
                None => {
                    let mut f = std::fs::File::open(path)
                        .map_err(|e| FigError::io("cannot read lazy image source", e))?;
                    doc.verify_lazy_source(&mut f)?;
                    lazy_file.insert(f)
                }
            };
            crate::archive::read_entry(file, entry)
        };
        let reader: Option<LazyResultReader<'_>> = lazy_source.map(|_| &mut read_from_disk as _);
        encode_clipboard_html_inner(doc, roots, paste_id, file_key, reader)?
    };
    if let Some(mut file) = lazy_file {
        doc.verify_lazy_source(&mut file)?;
    }
    Ok(html)
}

/// [`encode_clipboard_html`] reading any lazily opened image entries through `lazy_reader`.
///
/// When `lazy_reader` is `None` or returns `None` for a referenced entry in
/// [`Document::lazy_images`], encoding fails rather than silently dropping the image.
pub fn encode_clipboard_html_with_reader(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: Option<&str>,
    lazy_reader: Option<LazyImageReader<'_>>,
) -> Result<String, FigError> {
    let mut read_with_cb = |entry: &crate::archive::Entry| -> Result<Vec<u8>, FigError> {
        let reader = lazy_reader
            .ok_or_else(|| FigError::malformed(format!("cannot read lazy image {}", entry.name)))?;
        reader(entry)
            .ok_or_else(|| FigError::malformed(format!("cannot read lazy image {}", entry.name)))
    };
    let reader: Option<LazyResultReader<'_>> = lazy_reader.map(|_| &mut read_with_cb as _);
    encode_clipboard_html_inner(doc, roots, paste_id, file_key, reader)
}

fn encode_clipboard_html_inner(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: Option<&str>,
    lazy_reader: Option<LazyResultReader<'_>>,
) -> Result<String, FigError> {
    let key = file_key
        .map(str::to_owned)
        .or_else(|| {
            doc.source
                .message_extra
                .get("pasteFileKey")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "figstudio".into());

    let (kiwi, nodes) = encode_subset(doc, roots, paste_id, &key)?;
    let images = referenced_images(doc, &nodes, lazy_reader)?;
    let images_span = if images.is_empty() {
        String::new()
    } else {
        let map: BTreeMap<&str, String> = images
            .iter()
            .map(|(h, b)| (h.as_str(), B64.encode(b)))
            .collect();
        let json = serde_json::to_vec(&map)
            .map_err(|e| FigError::malformed(format!("cannot serialize images: {e}")))?;
        format!(
            "<span data-figstudio-images=\"{IMAGES_START}{}{IMAGES_END}\"></span>",
            B64.encode(json)
        )
    };
    let meta = FigMeta {
        file_key: key,
        paste_id,
        data_type: "scene".into(),
    };
    let meta_json = serde_json::to_vec(&meta)
        .map_err(|e| FigError::malformed(format!("cannot serialize figmeta: {e}")))?;
    let meta_b64 = B64.encode(&meta_json);
    let kiwi_b64 = B64.encode(&kiwi);

    let fallback_label: Vec<&str> = roots
        .iter()
        .filter_map(|&id| doc.node(id).map(|n| n.name.as_str()))
        .filter(|s| !s.is_empty())
        .collect();
    let joined_label = fallback_label.join("\n");
    let plain = html_escape::encode_text(&joined_label);

    Ok(format!(
        "<meta charset=\"utf-8\"><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>{images_span}<span style=\"white-space:pre-wrap;\">{plain}</span>"
    ))
}

/// Decodes a Figma HTML clipboard string (or raw `fig-kiwi` bytes if passed as base64/text).
///
/// When HTML `data-buffer` attributes are present, reads `(figma)` and `(figmeta)` strictly from
/// `data-buffer` and `data-metadata` attributes so marker-like text in display labels cannot
/// spoof or corrupt decoding. Falls back to bare comment markers only when no `data-buffer`
/// attribute is present.
pub fn decode_clipboard_html(html: &str) -> Result<ClipboardPayload, FigError> {
    let attrs = extract_clipboard_attrs(html);
    let (kiwi_bytes, meta_b64) = if attrs.saw_data_buffer {
        let kiwi_b64 = attrs
            .data_buffers
            .first()
            .and_then(|attr| extract_marker(attr, "<!--(figma)", "(/figma)-->"))
            .ok_or_else(|| FigError::malformed("clipboard HTML has no (figma) data-buffer"))?;
        let kiwi_bytes = B64
            .decode(kiwi_b64.trim())
            .map_err(|e| FigError::malformed(format!("invalid base64 in (figma) buffer: {e}")))?;
        (kiwi_bytes, attrs.figmeta_marker)
    } else {
        let unescaped = html_escape::decode_html_entities(html);
        let kiwi_b64 = extract_marker(&unescaped, "<!--(figma)", "(/figma)-->")
            .or_else(|| extract_marker(&unescaped, "(figma)", "(/figma)"))
            .ok_or_else(|| FigError::malformed("clipboard HTML has no (figma) data-buffer"))?;
        let kiwi_bytes = B64
            .decode(kiwi_b64.trim())
            .map_err(|e| FigError::malformed(format!("invalid base64 in (figma) buffer: {e}")))?;
        let meta = extract_marker(&unescaped, "<!--(figmeta)", "(/figmeta)-->")
            .or_else(|| extract_marker(&unescaped, "(figmeta)", "(/figmeta)"))
            .map(str::to_owned);
        (kiwi_bytes, meta)
    };

    let meta = if let Some(meta_b64) = meta_b64 {
        let meta_bytes = B64
            .decode(meta_b64.trim())
            .map_err(|e| FigError::malformed(format!("invalid base64 in (figmeta): {e}")))?;
        serde_json::from_slice(&meta_bytes)
            .map_err(|e| FigError::malformed(format!("invalid figmeta JSON: {e}")))?
    } else {
        FigMeta::default()
    };

    let mut images = Vec::new();
    if let Some(b64) = attrs.figstudio_images_marker {
        let json = B64
            .decode(b64.trim())
            .map_err(|e| FigError::malformed(format!("invalid base64 in images span: {e}")))?;
        let map: BTreeMap<String, String> = serde_json::from_slice(&json)
            .map_err(|e| FigError::malformed(format!("invalid images span JSON: {e}")))?;
        for (hash, b64) in map {
            let bytes = B64
                .decode(b64)
                .map_err(|e| FigError::malformed(format!("invalid base64 image {hash}: {e}")))?;
            // Clipboard text is untrusted: an image is only accepted under its own hash.
            if crate::sha1::sha1_hex(&bytes) != hash {
                return Err(FigError::malformed(format!(
                    "clipboard image does not match its hash {hash}"
                )));
            }
            images.push((hash, bytes));
        }
    }

    Ok(ClipboardPayload {
        meta,
        kiwi_bytes,
        images,
    })
}

fn is_valid_figma_buffer_b64(raw_b64: &str) -> bool {
    let trimmed = raw_b64.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(bytes) = B64.decode(trimmed) else {
        return false;
    };
    bytes.starts_with(b"fig-") || bytes.starts_with(b"PK")
}

/// Returns `true` when `s` carries a complete Figma clipboard buffer envelope
/// (`<!--(figma)...(/figma)-->`, raw or HTML-entity-escaped including `&#47;`) containing a
/// valid base64-encoded Figma (`fig-*` or ZIP) payload, so UI paste handlers do not misroute
/// ordinary plain text quoting markers into the markup decoder.
pub fn has_clipboard_envelope(s: &str) -> bool {
    if !s.contains("figma") {
        return false;
    }
    let attrs = extract_clipboard_attrs(s);
    if attrs.saw_data_buffer {
        return attrs.data_buffers.iter().any(|attr| {
            extract_marker(attr, "<!--(figma)", "(/figma)-->")
                .is_some_and(is_valid_figma_buffer_b64)
        });
    }
    let unescaped = html_escape::decode_html_entities(s);
    let trimmed = unescaped
        .strip_prefix('\u{feff}')
        .unwrap_or(&unescaped)
        .trim();
    if !(trimmed.starts_with("<!--(figma)") || trimmed.starts_with("<!--(figmeta)")) {
        return false;
    }
    extract_marker(trimmed, "<!--(figma)", "(/figma)-->").is_some_and(is_valid_figma_buffer_b64)
}

fn extract_marker<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let rest = &s[i..];
    let j = rest.find(end)?;
    Some(&rest[..j])
}

const ATTR_DATA_BUFFER: u8 = 1 << 0;
const ATTR_DATA_METADATA: u8 = 1 << 1;
const ATTR_DATA_IMAGES: u8 = 1 << 2;

#[derive(Default)]
struct ClipboardHtmlAttrs {
    saw_data_buffer: bool,
    data_buffers: Vec<StrTendril>,
    figmeta_marker: Option<String>,
    figstudio_images_marker: Option<String>,
}

/// Compact `Copy` node handle for `html5ever`'s `TreeBuilder`.
///
/// Unique `QualName`s are interned in `ClipboardTreeSink::names` (typically < 32 entries even
/// for huge documents), so popped elements drop immediately with O(depth) live handles, flat
/// non-recursive drop, and cheap `Copy` cloning inside `TreeBuilder::in_scope`.
#[derive(Copy, Clone)]
struct NodeHandle {
    id: u64,
    name_idx: u32,
    mathml_integration_point: bool,
    is_template_contents: bool,
}

struct ClipboardTreeSink {
    next_id: Cell<u64>,
    names: RefCell<Vec<QualName>>,
    name_index: RefCell<HashMap<QualName, u32>>,
    html_elem: Cell<Option<(u64, u8)>>,
    body_elem: Cell<Option<(u64, u8)>>,
    seen_buffer_spans: RefCell<HashSet<(*const u8, usize)>>,
    attrs: RefCell<ClipboardHtmlAttrs>,
}

impl ClipboardTreeSink {
    fn new() -> Self {
        let empty = QualName::new(None, html5ever::ns!(), html5ever::local_name!(""));
        let mut name_index = HashMap::new();
        name_index.insert(empty.clone(), 0);
        Self {
            // Reserve 0 for the Document handle and name_idx 0 for non-element nodes.
            next_id: Cell::new(1),
            names: RefCell::new(vec![empty]),
            name_index: RefCell::new(name_index),
            html_elem: Cell::new(None),
            body_elem: Cell::new(None),
            seen_buffer_spans: RefCell::new(HashSet::new()),
            attrs: RefCell::new(ClipboardHtmlAttrs::default()),
        }
    }

    fn alloc_id(&self) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id.wrapping_add(1));
        id
    }

    fn intern_name(&self, name: QualName) -> u32 {
        if let Some(&idx) = self.name_index.borrow().get(&name) {
            return idx;
        }
        let mut names = self.names.borrow_mut();
        let Ok(idx) = u32::try_from(names.len()) else {
            return 0;
        };
        names.push(name.clone());
        self.name_index.borrow_mut().insert(name, idx);
        idx
    }

    fn non_element_handle(id: u64) -> NodeHandle {
        NodeHandle {
            id,
            name_idx: 0,
            mathml_integration_point: false,
            is_template_contents: false,
        }
    }

    fn record_attrs(&self, attrs: Vec<Attribute>, skip_mask: u8) -> u8 {
        if attrs.is_empty() {
            return 0;
        }
        let mut added = 0u8;
        let mut out = self.attrs.borrow_mut();
        for attr in attrs {
            if attr.name.ns != html5ever::ns!() {
                continue;
            }
            match attr.name.local.as_ref() {
                "data-buffer" if (skip_mask | added) & ATTR_DATA_BUFFER == 0 => {
                    added |= ATTR_DATA_BUFFER;
                    out.saw_data_buffer = true;
                    // Every value containing `<!--(figma)...(/figma)-->` is at least 22 bytes,
                    // above tendril's 8-byte inline threshold, so its refcounted heap buffer
                    // address stays stable while retained in `out.data_buffers`. Tracking
                    // `(ptr, len)` prevents active formatting element reconstruction from
                    // amplifying memory or duplicating work.
                    if extract_marker(&attr.value, "<!--(figma)", "(/figma)-->").is_some()
                        && self
                            .seen_buffer_spans
                            .borrow_mut()
                            .insert((attr.value.as_ptr(), attr.value.len()))
                    {
                        out.data_buffers.push(attr.value);
                    }
                }
                "data-metadata" if (skip_mask | added) & ATTR_DATA_METADATA == 0 => {
                    added |= ATTR_DATA_METADATA;
                    if out.figmeta_marker.is_none()
                        && let Some(b64) =
                            extract_marker(&attr.value, "<!--(figmeta)", "(/figmeta)-->")
                    {
                        out.figmeta_marker = Some(b64.to_owned());
                    }
                }
                "data-figstudio-images" if (skip_mask | added) & ATTR_DATA_IMAGES == 0 => {
                    added |= ATTR_DATA_IMAGES;
                    if out.figstudio_images_marker.is_none()
                        && let Some(b64) = extract_marker(&attr.value, IMAGES_START, IMAGES_END)
                    {
                        out.figstudio_images_marker = Some(b64.to_owned());
                    }
                }
                _ => {}
            }
        }
        added
    }
}

impl TreeSink for ClipboardTreeSink {
    type Handle = NodeHandle;
    type Output = ClipboardHtmlAttrs;
    type ElemName<'a>
        = Ref<'a, QualName>
    where
        Self: 'a;

    fn finish(self) -> Self::Output {
        self.attrs.into_inner()
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> Self::Handle {
        Self::non_element_handle(0)
    }

    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> Self::ElemName<'a> {
        Ref::map(self.names.borrow(), |names| {
            names
                .get(usize::try_from(target.name_idx).unwrap_or(0))
                .unwrap_or(&names[0])
        })
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Self::Handle {
        let id = self.alloc_id();
        if name.ns == html5ever::ns!(html) {
            let added = self.record_attrs(attrs, 0);
            if name.local == html5ever::local_name!("html") && self.html_elem.get().is_none() {
                self.html_elem.set(Some((id, added)));
            } else if name.local == html5ever::local_name!("body") && self.body_elem.get().is_none()
            {
                self.body_elem.set(Some((id, added)));
            }
        }
        let name_idx = self.intern_name(name);
        NodeHandle {
            id,
            name_idx,
            mathml_integration_point: flags.mathml_annotation_xml_integration_point,
            is_template_contents: false,
        }
    }

    fn create_comment(&self, _text: StrTendril) -> Self::Handle {
        Self::non_element_handle(self.alloc_id())
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Self::Handle {
        Self::non_element_handle(self.alloc_id())
    }

    fn append(&self, _parent: &Self::Handle, _child: NodeOrText<Self::Handle>) {}

    fn append_based_on_parent_node(
        &self,
        _element: &Self::Handle,
        _prev_element: &Self::Handle,
        _child: NodeOrText<Self::Handle>,
    ) {
    }

    fn append_doctype_to_document(
        &self,
        _name: StrTendril,
        _public_id: StrTendril,
        _system_id: StrTendril,
    ) {
    }

    fn get_template_contents(&self, target: &Self::Handle) -> Self::Handle {
        NodeHandle {
            id: target.id,
            name_idx: 0,
            mathml_integration_point: false,
            is_template_contents: true,
        }
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        x.id == y.id && x.is_template_contents == y.is_template_contents
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, _sibling: &Self::Handle, _new_node: NodeOrText<Self::Handle>) {}

    fn add_attrs_if_missing(&self, target: &Self::Handle, attrs: Vec<Attribute>) {
        let is_html_ns = self.elem_name(target).ns == html5ever::ns!(html);
        if !is_html_ns {
            return;
        }
        if let Some((id, mask)) = self.html_elem.get()
            && target.id == id
        {
            let added = self.record_attrs(attrs, mask);
            self.html_elem.set(Some((id, mask | added)));
        } else if let Some((id, mask)) = self.body_elem.get()
            && target.id == id
        {
            let added = self.record_attrs(attrs, mask);
            self.body_elem.set(Some((id, mask | added)));
        } else {
            let _ = self.record_attrs(attrs, 0);
        }
    }

    fn remove_from_parent(&self, _target: &Self::Handle) {}

    fn reparent_children(&self, _node: &Self::Handle, _new_parent: &Self::Handle) {}

    fn is_mathml_annotation_xml_integration_point(&self, handle: &Self::Handle) -> bool {
        handle.mathml_integration_point
    }

    fn allow_declarative_shadow_roots(&self, _intended_parent: &Self::Handle) -> bool {
        false
    }
}

/// Extracts `data-buffer`, `data-metadata`, and `data-figstudio-images` attribute values from
/// HTML elements via `html5ever`'s WHATWG HTML5 tree builder (single-pass entity decoding, full
/// foreign-content `<svg>`/`<math>` / CDATA / HTML integration point / rawtext / RCDATA /
/// script / plaintext handling, without retaining a DOM tree).
fn extract_clipboard_attrs(html: &str) -> ClipboardHtmlAttrs {
    const CHUNK_BYTES: usize = 64 * 1024;
    let mut rest = html.strip_prefix('\u{feff}').unwrap_or(html);
    let mut parser = html5ever::parse_document(
        ClipboardTreeSink::new(),
        ParseOpts {
            tokenizer: TokenizerOpts {
                discard_bom: false,
                ..Default::default()
            },
            tree_builder: TreeBuilderOpts::default(),
        },
    );
    while !rest.is_empty() {
        let mut split = rest.len().min(CHUNK_BYTES);
        while !rest.is_char_boundary(split) {
            split -= 1;
        }
        let (chunk, tail) = rest.split_at(split);
        parser.process(StrTendril::from(chunk));
        rest = tail;
    }
    parser.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_payload() -> (Vec<u8>, String, String) {
        let raw_kiwi = b"fig-kiwi-test-payload".to_vec();
        let kiwi_b64 = B64.encode(&raw_kiwi);
        let meta_json = r#"{"fileKey":"real-key","pasteID":42,"dataType":"scene"}"#;
        let meta_b64 = B64.encode(meta_json.as_bytes());
        (raw_kiwi, kiwi_b64, meta_b64)
    }

    #[test]
    fn ignores_spoofed_data_buffer_inside_rawtext_and_rcdata_elements() {
        let (raw_kiwi, kiwi_b64, meta_b64) = sample_payload();
        let spoof_b64 = B64.encode(b"fig-spoof");

        for tag in [
            "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
        ] {
            let spoof_only = format!(
                "<{tag}><span data-buffer=\"<!--(figma){spoof_b64}(/figma)-->\"></span></{tag}>"
            );
            assert!(
                !has_clipboard_envelope(&spoof_only),
                "spoofed data-buffer inside <{tag}> must not be treated as a clipboard envelope"
            );

            let html = format!(
                "<{tag}><span data-metadata=\"<!--(figmeta)NOT_BASE64(/figmeta)-->\" data-buffer=\"<!--(figma)NOT_BASE64(/figma)-->\"></span></{tag}><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"
            );
            assert!(
                has_clipboard_envelope(&html),
                "real span after <{tag}> must be recognized"
            );
            let payload = decode_clipboard_html(&html)
                .unwrap_or_else(|e| panic!("failed to ignore spoof inside <{tag}>: {e}"));
            assert_eq!(payload.kiwi_bytes, raw_kiwi);
            assert_eq!(payload.meta.file_key, "real-key");
            assert_eq!(payload.meta.paste_id, 42);
        }

        // `<plaintext>` consumes the rest of the stream as raw text with no closing tag.
        let plaintext_spoof =
            format!("<plaintext><span data-buffer=\"<!--(figma){spoof_b64}(/figma)-->\"></span>");
        assert!(!has_clipboard_envelope(&plaintext_spoof));
        let plaintext_after_real = format!(
            "<span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span><plaintext><span data-metadata=\"<!--(figmeta)NOT_BASE64(/figmeta)-->\"></span>"
        );
        let payload = decode_clipboard_html(&plaintext_after_real)
            .expect("real span before <plaintext> must decode without seeing spoof after it");
        assert_eq!(payload.kiwi_bytes, raw_kiwi);
        assert_eq!(payload.meta, FigMeta::default());
    }

    #[test]
    fn ignores_spoofed_span_inside_cdata_section() {
        let (raw_kiwi, kiwi_b64, meta_b64) = sample_payload();
        let spoof_b64 = B64.encode(b"fig-spoof");

        // Real WHATWG HTML5 CDATA sections only exist in foreign content (`<svg>` / `<math>`).
        // Putting `>` before `<span` ensures a tokenizer in HTML namespace (BogusComment) would
        // close early and mistakenly parse the spoofed `<span>`.
        for foreign in ["svg", "math"] {
            let cdata_only = format!(
                "<{foreign}><![CDATA[a > <span data-buffer=\"<!--(figma){spoof_b64}(/figma)-->\"></span>]]></{foreign}>"
            );
            assert!(
                !has_clipboard_envelope(&cdata_only),
                "spoofed span after `>` inside <{foreign}> CDATA must not be treated as a real envelope"
            );

            let html = format!(
                "<{foreign}><![CDATA[a > <span data-metadata=\"<!--(figmeta)NOT_BASE64(/figmeta)-->\" data-buffer=\"<!--(figma)NOT_BASE64(/figma)-->\"></span>]]></{foreign}><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"
            );
            assert!(
                has_clipboard_envelope(&html),
                "real span after <{foreign}> CDATA section must be detected"
            );
            let payload = decode_clipboard_html(&html).unwrap_or_else(|e| {
                panic!("real span after <{foreign}> CDATA section must decode cleanly: {e}")
            });
            assert_eq!(payload.kiwi_bytes, raw_kiwi);
            assert_eq!(payload.meta.file_key, "real-key");
        }
    }

    #[test]
    fn handles_foreign_self_closing_raw_tags_and_html_integration_points() {
        let (raw_kiwi, kiwi_b64, meta_b64) = sample_payload();
        let img_bytes = b"figstudio-foreign-test-image".to_vec();
        let img_hash = crate::sha1::sha1_hex(&img_bytes);
        let img_json = serde_json::to_vec(&BTreeMap::from([(
            img_hash.as_str(),
            B64.encode(&img_bytes),
        )]))
        .unwrap();
        let img_b64 = B64.encode(&img_json);

        // Per WHATWG HTML5 §13.2.6.5 ("in foreign content"), self-closing `<title/>`, `<style/>`,
        // `<script/>`, and `<plaintext/>` inside `<svg>`/`<math>` never enter rawtext/RCDATA/
        // script/plaintext tokenizer states.
        for prefix in [
            "<svg><title/></svg>",
            "<svg><style/></svg>",
            "<svg><script/></svg>",
            "<svg><plaintext/></svg>",
            "<math><title/></math>",
        ] {
            let html = format!(
                "{prefix}<span style=\"white-space:pre-wrap;\">&lt;!--(figma)SPOOF(/figma)--&gt;</span><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span><span data-figstudio-images=\"{IMAGES_START}{img_b64}{IMAGES_END}\"></span>"
            );
            assert!(
                has_clipboard_envelope(&html),
                "real span after {prefix} must be recognized as a clipboard envelope"
            );
            let payload = decode_clipboard_html(&html)
                .unwrap_or_else(|e| panic!("decode after {prefix} failed: {e}"));
            assert_eq!(payload.kiwi_bytes, raw_kiwi);
            assert_eq!(payload.meta.file_key, "real-key");
            assert_eq!(
                payload.images,
                vec![(img_hash.clone(), img_bytes.clone())],
                "data-figstudio-images after {prefix} must not be swallowed"
            );
        }

        // HTML integration points inside foreign content (`<svg><foreignObject>` and MathML
        // `<annotation-xml encoding="text/html">`) parse nested `<span>` in the HTML namespace.
        for wrapped in [
            format!(
                "<svg><foreignObject><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span></foreignObject></svg>"
            ),
            format!(
                "<math><annotation-xml encoding=\"text/html\"><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span></annotation-xml></math>"
            ),
        ] {
            assert!(
                has_clipboard_envelope(&wrapped),
                "HTML integration point envelope must be recognized: {wrapped}"
            );
            let payload = decode_clipboard_html(&wrapped)
                .unwrap_or_else(|e| panic!("HTML integration point decode failed: {e}"));
            assert_eq!(payload.kiwi_bytes, raw_kiwi);
            assert_eq!(payload.meta.file_key, "real-key");
        }

        // Non-HTML foreign elements (e.g. `<svg><g data-buffer=...>`) must not act as HTML
        // clipboard attribute carriers.
        let spoof_b64 = B64.encode(b"fig-spoof");
        let svg_g_only =
            format!("<svg><g data-buffer=\"<!--(figma){spoof_b64}(/figma)-->\"></g></svg>");
        assert!(
            !has_clipboard_envelope(&svg_g_only),
            "SVG <g> data-buffer attribute must not match as an HTML clipboard envelope"
        );
    }

    #[test]
    fn handles_deeply_nested_hostile_html_without_panic() {
        let (raw_kiwi, kiwi_b64, _) = sample_payload();
        let depth = 10_000;
        let mut html = String::with_capacity(depth * 11 + 128);
        for _ in 0..depth {
            html.push_str("<div>");
        }
        html.push_str(&format!(
            "<span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"
        ));
        for _ in 0..depth {
            html.push_str("</div>");
        }
        assert!(has_clipboard_envelope(&html));
        let payload = decode_clipboard_html(&html)
            .expect("deeply nested HTML must decode without stack overflow or panic");
        assert_eq!(payload.kiwi_bytes, raw_kiwi);

        // Active formatting element reconstruction across many `<p>` blocks must not blow up
        // memory or duplicate payload processing.
        let mut fmt_html = format!("<b data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\">");
        for _ in 0..500 {
            fmt_html.push_str("<p>x</p>");
        }
        assert!(has_clipboard_envelope(&fmt_html));
        let attrs = extract_clipboard_attrs(&fmt_html);
        assert_eq!(
            attrs.data_buffers.len(),
            1,
            "formatting element reconstruction must not duplicate identical data-buffer spans"
        );

        // Many duplicate attributes on one tag must stay bounded and keep the first value per
        // WHATWG HTML5.
        let mut dup_attr_html = format!("<span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"");
        for _ in 0..10_000 {
            dup_attr_html.push_str(" data-buffer=\"<!--(figma)NOT_BASE64(/figma)-->\"");
        }
        dup_attr_html.push_str("></span>");
        assert!(has_clipboard_envelope(&dup_attr_html));
        let payload = decode_clipboard_html(&dup_attr_html)
            .expect("duplicate attributes must keep the first value without panic");
        assert_eq!(payload.kiwi_bytes, raw_kiwi);

        // Duplicate `<body>` merges missing attributes (`add_attrs_if_missing`) without
        // overwriting an attribute already set on the first `<body>`.
        let merged_body =
            format!("<body><body data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></body>");
        assert!(has_clipboard_envelope(&merged_body));
        assert_eq!(
            decode_clipboard_html(&merged_body).unwrap().kiwi_bytes,
            raw_kiwi
        );
        let kept_first_body = format!(
            "<body data-buffer=\"first\"><body data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></body>"
        );
        assert!(!has_clipboard_envelope(&kept_first_body));
    }

    #[test]
    fn has_clipboard_envelope_strips_leading_bom_in_bare_marker_fallback() {
        let bom_bare = "\u{feff}<!--(figma)ZmlnLWtpd2ktcmVhbC1wYXlsb2Fk(/figma)-->";
        assert!(
            has_clipboard_envelope(bom_bare),
            "leading UTF-8 BOM before bare (figma) marker must match decode_clipboard_html"
        );
        let payload = decode_clipboard_html(bom_bare)
            .expect("bare (figma) marker with leading BOM must decode");
        assert_eq!(payload.kiwi_bytes, b"fig-kiwi-real-payload");
    }

    #[test]
    fn rejects_double_encoded_markers_consistently_in_attributes() {
        let (raw_kiwi, kiwi_b64, _) = sample_payload();

        // Double-encoded `data-metadata` with no real `data-metadata` must be ignored rather than
        // matched via bare `(figmeta)...(/figmeta)` and failing base64 decode.
        let spoofed_meta_only = format!(
            "<span data-metadata=\"&amp;lt;!--(figmeta)GARBAGE(/figmeta)--&amp;gt;\"></span><span data-buffer=\"&lt;!--(figma){kiwi_b64}(/figma)--&gt;\"></span>"
        );
        assert!(has_clipboard_envelope(&spoofed_meta_only));
        let payload = decode_clipboard_html(&spoofed_meta_only).expect(
            "double-encoded garbage data-metadata without a real one must yield default meta",
        );
        assert_eq!(payload.kiwi_bytes, raw_kiwi);
        assert_eq!(payload.meta, FigMeta::default());

        // Double-encoded `data-buffer` must be rejected by BOTH `has_clipboard_envelope` and
        // `decode_clipboard_html` (no bare pass-2 match inside attributes).
        let double_encoded_buf =
            format!("<span data-buffer=\"&amp;lt;!--(figma){kiwi_b64}(/figma)--&amp;gt;\"></span>");
        assert!(!has_clipboard_envelope(&double_encoded_buf));
        assert!(
            decode_clipboard_html(&double_encoded_buf).is_err(),
            "double-encoded data-buffer must fail decode just as has_clipboard_envelope rejects it"
        );
    }

    #[test]
    fn recovers_past_abrupt_empty_comments() {
        let (raw_kiwi, kiwi_b64, meta_b64) = sample_payload();
        for comment in ["<!-->", "<!--->"] {
            let html = format!(
                "{comment}<span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"
            );
            assert!(
                has_clipboard_envelope(&html),
                "envelope after abrupt comment {comment} must be detected"
            );
            let payload = decode_clipboard_html(&html)
                .unwrap_or_else(|e| panic!("failed after abrupt comment {comment}: {e}"));
            assert_eq!(payload.kiwi_bytes, raw_kiwi);
            assert_eq!(payload.meta.file_key, "real-key");
        }
    }

    #[test]
    fn extracts_attributes_after_slash_separators() {
        let (raw_kiwi, kiwi_b64, meta_b64) = sample_payload();
        for html in [
            format!("<span/data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"),
            format!("<span foo/data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"),
            format!(
                "<span/data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"/data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"
            ),
        ] {
            assert!(
                has_clipboard_envelope(&html),
                "slash-separated attribute must be recognized in {html}"
            );
            let payload = decode_clipboard_html(&html)
                .unwrap_or_else(|e| panic!("slash-separated decode failed for {html}: {e}"));
            assert_eq!(payload.kiwi_bytes, raw_kiwi);
        }
    }

    #[test]
    fn decodes_entities_once_and_recovers_past_unquoted_apostrophe() {
        let (raw_kiwi, kiwi_b64, meta_b64) = sample_payload();

        // Double-encoded entities must decode only once (`&amp;lt;` -> `&lt;`), never into `<!--`.
        let double_encoded_only =
            format!("<span data-buffer=\"&amp;lt;!--(figma){kiwi_b64}(/figma)--&amp;gt;\"></span>");
        assert!(
            !has_clipboard_envelope(&double_encoded_only),
            "double-encoded envelope must not match after single-pass WHATWG entity decoding"
        );

        let html = format!(
            "<div title=it's><span data-metadata=\"&amp;lt;!--(figmeta)GARBAGE(/figmeta)--&amp;gt;\"></span><span data-metadata=\"&lt;!--(figmeta){meta_b64}(&#47;figmeta)--&gt;\"></span><span data-buffer=\"&amp;lt;!--(figma)GARBAGE(/figma)--&amp;gt;\"></span><span data-buffer=\"&lt;!--(figma){kiwi_b64}(&#47;figma)--&gt;\"></span></div>"
        );
        assert!(has_clipboard_envelope(&html));
        let payload = decode_clipboard_html(&html)
            .expect("single-pass entity decoding with &#47; and unquoted apostrophe must succeed");
        assert_eq!(payload.kiwi_bytes, raw_kiwi);
        assert_eq!(payload.meta.file_key, "real-key");
    }
}
