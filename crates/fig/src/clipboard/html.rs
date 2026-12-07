//! HTML clipboard container (`figmeta` + `fig-kiwi` + `figstudio-images`) encode/decode.

use std::cell::RefCell;
use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts, states,
};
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
    let (kiwi_b64, meta_b64) = if !attrs.data_buffers.is_empty() {
        let kiwi = extract_marker_from_attrs(
            &attrs.data_buffers,
            "<!--(figma)",
            "(/figma)-->",
            "(figma)",
            "(/figma)",
        )
        .ok_or_else(|| FigError::malformed("clipboard HTML has no (figma) data-buffer"))?;
        let meta = extract_marker_from_attrs(
            &attrs.data_metadatas,
            "<!--(figmeta)",
            "(/figmeta)-->",
            "(figmeta)",
            "(/figmeta)",
        );
        (kiwi, meta)
    } else {
        let unescaped = html_escape::decode_html_entities(html);
        let kiwi = extract_marker(&unescaped, "<!--(figma)", "(/figma)-->")
            .or_else(|| extract_marker(&unescaped, "(figma)", "(/figma)"))
            .map(str::to_owned)
            .ok_or_else(|| FigError::malformed("clipboard HTML has no (figma) data-buffer"))?;
        let meta = extract_marker(&unescaped, "<!--(figmeta)", "(/figmeta)-->")
            .or_else(|| extract_marker(&unescaped, "(figmeta)", "(/figmeta)"))
            .map(str::to_owned);
        (kiwi, meta)
    };
    let kiwi_bytes = B64
        .decode(kiwi_b64.trim())
        .map_err(|e| FigError::malformed(format!("invalid base64 in (figma) buffer: {e}")))?;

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
    for attr in &attrs.data_figstudio_images {
        if let Some(b64) = extract_marker(attr, IMAGES_START, IMAGES_END) {
            let json = B64
                .decode(b64.trim())
                .map_err(|e| FigError::malformed(format!("invalid base64 in images span: {e}")))?;
            let map: BTreeMap<String, String> = serde_json::from_slice(&json)
                .map_err(|e| FigError::malformed(format!("invalid images span JSON: {e}")))?;
            for (hash, b64) in map {
                let bytes = B64.decode(b64).map_err(|e| {
                    FigError::malformed(format!("invalid base64 image {hash}: {e}"))
                })?;
                // Clipboard text is untrusted: an image is only accepted under its own hash.
                if crate::sha1::sha1_hex(&bytes) != hash {
                    return Err(FigError::malformed(format!(
                        "clipboard image does not match its hash {hash}"
                    )));
                }
                images.push((hash, bytes));
            }
            break;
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
    if !attrs.data_buffers.is_empty() {
        return attrs.data_buffers.iter().any(|attr| {
            extract_marker(attr, "<!--(figma)", "(/figma)-->")
                .is_some_and(is_valid_figma_buffer_b64)
        });
    }
    let unescaped = html_escape::decode_html_entities(s);
    let trimmed = unescaped.trim();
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

/// Searches already-decoded attribute values (from `html5ever`, which performs single-pass WHATWG
/// entity decoding) for comment-wrapped markers first, falling back to bare markers.
fn extract_marker_from_attrs(
    attrs: &[String],
    comment_start: &str,
    comment_end: &str,
    bare_start: &str,
    bare_end: &str,
) -> Option<String> {
    for attr in attrs {
        if let Some(found) = extract_marker(attr, comment_start, comment_end) {
            return Some(found.to_owned());
        }
    }
    for attr in attrs {
        if let Some(found) = extract_marker(attr, bare_start, bare_end) {
            return Some(found.to_owned());
        }
    }
    None
}

#[derive(Default)]
struct ClipboardHtmlAttrs {
    data_buffers: Vec<String>,
    data_metadatas: Vec<String>,
    data_figstudio_images: Vec<String>,
}

#[derive(Default)]
struct ClipboardAttrSink {
    attrs: RefCell<ClipboardHtmlAttrs>,
}

impl TokenSink for ClipboardAttrSink {
    type Handle = ();

    fn process_token(&self, token: Token, _line_number: u64) -> TokenSinkResult<Self::Handle> {
        let Token::TagToken(tag) = token else {
            return TokenSinkResult::Continue;
        };
        if tag.kind != TagKind::StartTag {
            return TokenSinkResult::Continue;
        }
        if !tag.attrs.is_empty() {
            let mut out = self.attrs.borrow_mut();
            for attr in tag.attrs {
                match attr.name.local.as_ref() {
                    "data-buffer" => out.data_buffers.push(attr.value.to_string()),
                    "data-metadata" => out.data_metadatas.push(attr.value.to_string()),
                    "data-figstudio-images" => {
                        out.data_figstudio_images.push(attr.value.to_string());
                    }
                    _ => {}
                }
            }
        }
        // Switch tokenizer state for WHATWG rawtext / RCDATA / script / plaintext elements so
        // tag-like text inside them cannot spoof real clipboard attributes.
        match tag.name.as_ref() {
            "script" => TokenSinkResult::RawData(states::ScriptData),
            "style" | "xmp" | "iframe" | "noembed" | "noframes" => {
                TokenSinkResult::RawData(states::Rawtext)
            }
            "textarea" | "title" => TokenSinkResult::RawData(states::Rcdata),
            "plaintext" => TokenSinkResult::Plaintext,
            _ => TokenSinkResult::Continue,
        }
    }
}

/// Extracts `data-buffer`, `data-metadata`, and `data-figstudio-images` attribute values from
/// HTML opening tags in a single WHATWG HTML5 tokenization pass (entities decoded once by
/// `html5ever`, no DOM tree construction).
fn extract_clipboard_attrs(html: &str) -> ClipboardHtmlAttrs {
    const CHUNK_BYTES: usize = 64 * 1024;
    let mut rest = html.strip_prefix('\u{feff}').unwrap_or(html);
    let input = BufferQueue::default();
    let tok = Tokenizer::new(
        ClipboardAttrSink::default(),
        TokenizerOpts {
            discard_bom: false,
            ..Default::default()
        },
    );
    while !rest.is_empty() {
        let mut split = rest.len().min(CHUNK_BYTES);
        while !rest.is_char_boundary(split) {
            split -= 1;
        }
        let (chunk, tail) = rest.split_at(split);
        input.push_back(StrTendril::from(chunk));
        let _ = tok.feed(&input);
        rest = tail;
    }
    tok.end();
    tok.sink.attrs.into_inner()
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

        let cdata_only =
            format!("<![CDATA[<span data-buffer=\"<!--(figma){spoof_b64}(/figma)-->\">]]>");
        assert!(
            !has_clipboard_envelope(&cdata_only),
            "spoofed span inside CDATA must not be treated as a real envelope"
        );

        let html = format!(
            "<![CDATA[<span data-metadata=\"<!--(figmeta)BAD(/figmeta)-->\" data-buffer=\"<!--(figma)BAD(/figma)-->\">]]><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>"
        );
        assert!(has_clipboard_envelope(&html));
        let payload = decode_clipboard_html(&html)
            .expect("real span after CDATA section must decode cleanly");
        assert_eq!(payload.kiwi_bytes, raw_kiwi);
        assert_eq!(payload.meta.file_key, "real-key");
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
