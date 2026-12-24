//! Expand the selected layers' export settings before opening one save dialog.
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Write};

use anyhow::{Context, Result, ensure};
use figstudio_fig::{Document, Guid, Val, edit::ExportSpec};
use figstudio_render::images::Images;
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{source::Source, worker::ExportFormat};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Job {
    pub root: Guid,
    pub name: String,
    pub format: ExportFormat,
    /// What the row asks for that this export does not draw; empty when all of it is drawn.
    pub gap: String,
}

const CONTENTS_GAP: &str = "overlapping layers not included by local export";
const BACKGROUND_GAP: &str = "export backgroundType not applied locally";
const ABSOLUTE_GAP: &str = "absolute bounds not applied";

pub(crate) fn spec(row: &Val) -> Option<ExportSpec> {
    let format = match row.text("imageType")? {
        "PNG" => "png",
        "JPEG" => "jpg",
        "SVG" => "svg",
        "PDF" => "pdf",
        "MP4" => "mp4",
        "GIF" => "gif",
        _ => return None,
    };
    let kind = row
        .path(&["constraint", "type"])
        .and_then(Val::as_str)
        .unwrap_or("CONTENT_SCALE");
    if !matches!(kind, "CONTENT_SCALE" | "CONTENT_WIDTH" | "CONTENT_HEIGHT") {
        return None;
    }
    let size = row
        .get("constraint")
        .and_then(|v| v.num("value"))
        .map_or(1.0, f64::from);
    Some(ExportSpec {
        format: format.into(),
        scale: (kind == "CONTENT_SCALE").then_some(size),
        width: (kind == "CONTENT_WIDTH").then_some(size),
        height: (kind == "CONTENT_HEIGHT").then_some(size),
        suffix: row.text("suffix").map(str::to_owned),
        contents_only: row.flag("contentsOnly"),
        background_type: row.text("backgroundType").map(str::to_owned),
        use_absolute_bounds: row.flag("useAbsoluteBounds"),
    })
}

pub(crate) fn jobs(doc: &Document, selected: &[Guid]) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    let mut used = BTreeSet::new();
    for &root in selected {
        let node = doc
            .node(root)
            .context("The selected layer no longer exists")?;
        let (w, h) = figstudio_render::geom::size(&node.data);
        for row in node.data.get("exportSettings").map_or(&[][..], Val::items) {
            let setting = spec(row).context("Unsupported export setting")?;
            let fps = row.num("frameRate").map(|f| f.round() as u32);
            let scale = match (setting.width, setting.height) {
                (Some(width), _) => width / w,
                (_, Some(height)) => height / h,
                _ => setting.scale.unwrap_or(1.0),
            };
            ensure!(scale.is_finite() && scale > 0., "Invalid export dimensions");
            let absolute_bounds = setting.use_absolute_bounds == Some(true)
                && node.kind == "TEXT"
                && matches!(setting.format.as_str(), "png" | "jpg" | "svg");
            let format = match setting.format.as_str() {
                "jpg" if absolute_bounds => ExportFormat::ConfiguredJpeg {
                    scale,
                    absolute_bounds,
                },
                "jpg" => ExportFormat::Jpeg(scale),
                "png" if absolute_bounds => ExportFormat::ConfiguredPng {
                    scale,
                    absolute_bounds,
                },
                "png" => ExportFormat::Png(scale),
                "svg" if absolute_bounds => ExportFormat::ConfiguredSvg {
                    scale,
                    absolute_bounds,
                },
                "svg" => ExportFormat::Svg(scale),
                "pdf" if !cfg!(target_arch = "wasm32") => ExportFormat::Pdf(scale),
                "mp4" => ExportFormat::Motion {
                    format: figstudio_video::Format::Mp4,
                    scale,
                    fps,
                },
                "gif" => ExportFormat::Motion {
                    format: figstudio_video::Format::Gif,
                    scale,
                    fps,
                },
                _ => anyhow::bail!("This export format requires the desktop app"),
            };
            let mut gaps = Vec::new();
            if setting.contents_only == Some(false) {
                gaps.push(CONTENTS_GAP);
            }
            if let Some("SOLID" | "GRID") = setting.background_type.as_deref() {
                gaps.push(BACKGROUND_GAP);
            }
            if setting.use_absolute_bounds == Some(true) && !absolute_bounds {
                gaps.push(ABSOLUTE_GAP);
            }
            let stem = format!(
                "{}{}",
                node.name,
                setting.suffix.as_deref().unwrap_or_default()
            )
            .replace(|c: char| c.is_control() || "/\\:*?\"<>|".contains(c), "_");
            let stem = stem.trim_matches([' ', '.']);
            let stem = if stem.is_empty() { "export" } else { stem };
            let mut name = stem.to_owned();
            let mut n = 1;
            while !used.insert((name.to_lowercase(), format.extension())) {
                n += 1;
                name = format!("{stem}-{n}");
            }
            jobs.push(Job {
                root,
                name,
                format,
                gap: gaps.join(", "),
            });
        }
    }
    ensure!(!jobs.is_empty(), "No export settings on the selection");
    Ok(jobs)
}

pub(crate) fn archive(
    images: Images,
    doc: &Document,
    source: Option<&Source>,
    jobs: Vec<Job>,
) -> Result<(Vec<u8>, String)> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let mut notes = BTreeMap::new();
    let mut total = 0usize;
    let mut written = 0usize;
    for job in jobs {
        let path = format!("{}.{}", job.name, job.format.extension());
        let motion = matches!(job.format, ExportFormat::Motion { .. });
        let (data, gaps) =
            match crate::export_bytes(images.clone(), doc, source, job.root, job.format) {
                Ok(done) => done,
                // A motion row the exporter cannot make (no animation, a rate it refuses) is
                // counted in the notes; the rest of the selection still exports.
                Err(e) if motion => {
                    *notes.entry(format!("not exported: {e}")).or_insert(0usize) += 1;
                    continue;
                }
                Err(e) => return Err(e),
            };
        total = total.saturating_add(data.len());
        ensure!(
            total <= crate::MAX_SVG_EXPORT_BYTES,
            "Export exceeds 256 MiB. Select fewer layers."
        );
        archive.start_file(
            path,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )?;
        archive.write_all(&data)?;
        written += 1;
        let gaps = [gaps.as_str(), job.gap.as_str()]
            .into_iter()
            .filter(|gap| !gap.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if !gaps.is_empty() {
            *notes.entry(gaps).or_insert(0usize) += 1;
        }
    }
    let gaps = notes
        .into_iter()
        .map(|(message, count)| format!("{count} × {message}"))
        .collect::<Vec<_>>()
        .join(", ");
    ensure!(written > 0, "No export could be made: {gaps}");
    Ok((archive.finish()?.into_inner(), gaps))
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
    use figstudio_fig::{Node, intern};

    use super::*;

    fn has_row(node: &Node, image_type: &str) -> bool {
        node.data.get("exportSettings").is_some_and(|rows| {
            rows.items()
                .iter()
                .any(|r| r.text("imageType") == Some(image_type))
        })
    }

    /// Replaces the export settings of the node at `index` in the test document.
    fn with_rows(doc: &mut Document, index: usize, rows: Vec<Val>) {
        doc.nodes[index].data.set("exportSettings", Val::Arr(rows));
    }

    fn row(doc: &Document, index: usize, image_type: &str) -> Val {
        doc.nodes[index]
            .data
            .get("exportSettings")
            .and_then(|rows| {
                rows.items()
                    .iter()
                    .find(|r| r.text("imageType") == Some(image_type))
            })
            .cloned()
            .expect("the fixture row")
    }

    /// The motion fixture, with the animated FRAME at the first index given MP4 and GIF rows,
    /// and a FRAME with a PNG row (no animation) at the second index.
    fn fixture() -> (Document, usize, usize) {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/motion.fig"
        );
        let mut doc = Document::open(path).expect("open the motion fixture");
        let motion = doc
            .nodes
            .iter()
            .position(|n| n.kind == "FRAME" && has_row(n, "MP4"))
            .expect("a motion frame with an MP4 row");
        let mut gif = row(&doc, motion, "MP4");
        gif.set("imageType", Val::Enum(intern("GIF")));
        let mp4 = row(&doc, motion, "MP4");
        with_rows(&mut doc, motion, vec![mp4, gif]);
        let still = doc
            .nodes
            .iter()
            .position(|n| {
                n.kind == "FRAME" && n.data.get("exportSettings").is_some() && !has_row(n, "MP4")
            })
            .expect("a FRAME with a PNG row");
        (doc, motion, still)
    }

    #[test]
    fn motion_rows_export_an_mp4_and_a_gif() {
        let (doc, motion, _) = fixture();
        let id = doc.nodes[motion].id;
        let jobs = jobs(&doc, &[id]).expect("MP4 and GIF rows are export settings");
        assert_eq!(jobs.len(), 2);
        let (zip, gaps) =
            archive(Images::default(), &doc, None, jobs).expect("the selection exports");
        assert!(!gaps.contains("not exported"), "{gaps}");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).expect("a zip");
        assert_eq!(zip.len(), 2);
        for (i, extension) in ["mp4", "gif"].iter().enumerate() {
            let mut file = zip.by_index(i).expect("an entry");
            let name = file.name().expect("a UTF-8 name").into_owned();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).expect("read the entry");
            assert!(name.ends_with(&format!(".{extension}")));
            if i == 0 {
                assert_eq!(bytes.get(4..8), Some(&b"ftyp"[..]), "{name} is not an MP4");
            } else {
                assert!(bytes.starts_with(b"GIF89a"), "{name} is not a GIF");
            }
        }
    }

    #[test]
    fn a_motion_row_without_an_animation_is_counted_not_fatal() {
        let (mut doc, motion, still) = fixture();
        let mp4 = row(&doc, motion, "MP4");
        with_rows(&mut doc, still, vec![mp4]);
        let ids = [doc.nodes[motion].id, doc.nodes[still].id];
        let jobs = jobs(&doc, &ids).expect("the selection has export settings");
        assert_eq!(jobs.len(), 3);
        let (zip, gaps) =
            archive(Images::default(), &doc, None, jobs).expect("the animated rows export");
        assert_eq!(
            zip::ZipArchive::new(std::io::Cursor::new(zip))
                .expect("a zip")
                .len(),
            2
        );
        assert!(gaps.contains("1 × not exported"), "{gaps}");
    }

    #[test]
    fn absolute_bounds_are_applied_only_to_text_png_jpg_and_svg_rows() {
        let (mut doc, index, _) = fixture();
        let mut row = row(&doc, index, "MP4");
        row.set("useAbsoluteBounds", Val::Bool(true));
        doc.nodes[index].kind = "TEXT".into();
        doc.nodes[index].data.set("type", Val::Enum(intern("TEXT")));
        let id = doc.nodes[index].id;
        for (image_type, extension) in [("PNG", "png"), ("JPEG", "jpg"), ("SVG", "svg")] {
            row.set("imageType", Val::Enum(intern(image_type)));
            with_rows(&mut doc, index, vec![row.clone()]);
            let job = jobs(&doc, &[id]).unwrap().remove(0);
            assert_eq!(job.format.extension(), extension);
            assert!(matches!(
                job.format,
                ExportFormat::ConfiguredPng {
                    absolute_bounds: true,
                    ..
                } | ExportFormat::ConfiguredJpeg {
                    absolute_bounds: true,
                    ..
                } | ExportFormat::ConfiguredSvg {
                    absolute_bounds: true,
                    ..
                }
            ));
            assert!(job.gap.is_empty());
        }

        doc.nodes[index].kind = "FRAME".into();
        doc.nodes[index]
            .data
            .set("type", Val::Enum(intern("FRAME")));
        for (image_type, extension) in [("PNG", "png"), ("JPEG", "jpg"), ("SVG", "svg")] {
            row.set("imageType", Val::Enum(intern(image_type)));
            with_rows(&mut doc, index, vec![row.clone()]);
            let job = jobs(&doc, &[id]).unwrap().remove(0);
            assert_eq!(job.format.extension(), extension);
            assert!(matches!(
                job.format,
                ExportFormat::Png(_) | ExportFormat::Jpeg(_) | ExportFormat::Svg(_)
            ));
            assert_eq!(job.gap, ABSOLUTE_GAP);
        }
    }

    #[test]
    fn unknown_formats_stay_unsupported() {
        let (doc, motion, _) = fixture();
        let mut tiff = row(&doc, motion, "MP4");
        tiff.set("imageType", Val::Enum(intern("TIFF")));
        assert!(spec(&tiff).is_none());
    }

    /// Applies one edit op to `doc` and returns the ids it created.
    fn apply(doc: &mut Document, history: &mut History, op: serde_json::Value) -> Vec<Guid> {
        let op: EditOp = serde_json::from_value(op).expect("a valid op");
        execute_edit_ops(doc, history, &[op], None, None, false)
            .expect("the op applies")
            .0
            .created_ids
    }

    /// A 100 x 100 blue frame on the motion fixture's page, with a 60 x 60 child overflowing
    /// its bottom-right corner and a drop shadow.
    fn constructed_frame() -> (Document, Guid) {
        use serde_json::json;
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/motion.fig"
        );
        let mut doc = Document::open(path).expect("open the motion fixture");
        let page = doc.pages[0].to_string();
        let mut history = History::new(20);
        let frame = apply(
            &mut doc,
            &mut history,
            json!({"op": "create_shape", "kind": "FRAME", "parent": page, "x": 0, "y": 0, "width": 100, "height": 100}),
        )[0];
        let id = frame.to_string();
        apply(
            &mut doc,
            &mut history,
            json!({"op": "set_solid_fill", "target": id, "hex": "#3366CC"}),
        );
        apply(
            &mut doc,
            &mut history,
            json!({"op": "create_shape", "kind": "RECTANGLE", "parent": id, "x": 80, "y": 80, "width": 60, "height": 60}),
        );
        apply(
            &mut doc,
            &mut history,
            json!({"op": "set_effects", "target": id, "drop_shadow": {"rgba": [0, 0, 0, 0.5], "offset": [10, 10], "radius": 4}}),
        );
        (doc, frame)
    }

    /// The first row of `frame` exported: the decoded PNG and the export's notes.
    fn exported(doc: &Document, frame: Guid) -> (image::RgbaImage, String) {
        let jobs = jobs(doc, &[frame]).expect("a PNG row");
        let (zip, gaps) = archive(Images::default(), doc, None, jobs).expect("the row exports");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).expect("a zip");
        let mut bytes = Vec::new();
        zip.by_index(0)
            .expect("one entry")
            .read_to_end(&mut bytes)
            .expect("read the entry");
        (
            image::load_from_memory(&bytes).expect("a PNG").to_rgba8(),
            gaps,
        )
    }

    #[test]
    fn text_absolute_bounds_set_png_jpg_and_svg_output_size() {
        let (mut doc, index, _) = fixture();
        let mut setting = row(&doc, index, "MP4");
        setting.set("imageType", Val::Enum(intern("PNG")));
        setting.set("useAbsoluteBounds", Val::Bool(true));
        with_rows(&mut doc, index, vec![setting.clone()]);
        doc.nodes[index].kind = "TEXT".into();
        doc.nodes[index].data.set("type", Val::Enum(intern("TEXT")));
        doc.nodes[index].data.set(
            "size",
            Val::Obj([("x", Val::Float(154.0)), ("y", Val::Float(29.0))].into()),
        );
        doc.nodes[index]
            .data
            .set("textAutoResize", Val::Enum(intern("HEIGHT")));
        doc.nodes[index]
            .data
            .set("textTruncation", Val::Enum(intern("DISABLED")));
        doc.nodes[index].data.set("fontSize", Val::Float(20.0));
        doc.nodes[index].data.set(
            "fontName",
            Val::Obj(
                [
                    ("family", Val::Str("Hack".into())),
                    ("style", Val::Str("Regular".into())),
                ]
                .into(),
            ),
        );
        doc.nodes[index].data.set(
            "textData",
            Val::Obj(
                [(
                    "characters",
                    Val::Str("Text overflowing beyond its configured layer bounds.".into()),
                )]
                .into(),
            ),
        );
        doc.nodes[index].data.set(
            "fillPaints",
            Val::Arr(vec![Val::Obj(
                [
                    ("type", Val::Enum(intern("SOLID"))),
                    (
                        "color",
                        Val::Obj(
                            [
                                ("r", Val::Float(1.0)),
                                ("g", Val::Float(0.0)),
                                ("b", Val::Float(0.0)),
                                ("a", Val::Float(1.0)),
                            ]
                            .into(),
                        ),
                    ),
                ]
                .into(),
            )]),
        );
        doc.nodes[index].data.set(
            "lineHeight",
            Val::Obj(
                [
                    ("units", Val::Enum(intern("PIXELS"))),
                    ("value", Val::Float(40.0)),
                ]
                .into(),
            ),
        );
        let id = doc.nodes[index].id;
        for image_type in ["PNG", "JPEG", "SVG"] {
            setting.set("imageType", Val::Enum(intern(image_type)));
            with_rows(&mut doc, index, vec![setting.clone()]);
            let jobs = jobs(&doc, &[id]).unwrap();
            let (zip, gaps) = archive(Images::default(), &doc, None, jobs).unwrap();
            assert!(gaps.is_empty(), "{image_type}: {gaps}");
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
            let mut bytes = Vec::new();
            zip.by_index(0).unwrap().read_to_end(&mut bytes).unwrap();
            if image_type == "SVG" {
                let svg = String::from_utf8(bytes).unwrap();
                assert!(svg.contains("width=\"154\""), "{svg}");
                assert!(svg.contains("height=\"29\""), "{svg}");
            } else {
                let image = image::load_from_memory(&bytes).unwrap();
                assert_eq!((image.width(), image.height()), (154, 29), "{image_type}");
                if image_type == "PNG" {
                    let rgba = image.to_rgba8();
                    assert!(
                        rgba.pixels().any(|pixel| pixel[3] == 0),
                        "transparent margin"
                    );
                    assert!(rgba.pixels().any(|pixel| pixel[3] > 0), "visible text");
                }
            }
        }
        setting.set("imageType", Val::Enum(intern("PNG")));
        setting.set("useAbsoluteBounds", Val::Bool(false));
        with_rows(&mut doc, index, vec![setting]);
        let jobs = jobs(&doc, &[id]).unwrap();
        let (zip, _) = archive(Images::default(), &doc, None, jobs).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        let mut bytes = Vec::new();
        zip.by_index(0).unwrap().read_to_end(&mut bytes).unwrap();
        let default = image::load_from_memory(&bytes).unwrap();
        assert!(
            default.height() > 29,
            "overflow was not clipped: {}",
            default.height()
        );
    }

    #[test]
    fn contents_only_false_is_preserved_and_reported_when_siblings_are_not_drawn() {
        use serde_json::json;
        let (mut doc, frame) = constructed_frame();
        let mut history = History::new(20);
        apply(
            &mut doc,
            &mut history,
            json!({
                "op":"edit_export_setting", "target":frame.to_string(), "index":0,
                "setting":{"format":"png", "scale":1.0, "contents_only":false}
            }),
        );
        let row = doc
            .node(frame)
            .unwrap()
            .data
            .get("exportSettings")
            .unwrap()
            .items()[0]
            .clone();
        assert_eq!(row.flag("contentsOnly"), Some(false));
        let (image, gaps) = exported(&doc, frame);
        assert_eq!(image.dimensions(), (101, 101));
        assert!(
            gaps.contains("overlapping layers not included by local export"),
            "{gaps}"
        );
    }

    #[test]
    fn default_png_export_keeps_frame_fill_and_preserves_row_background_type() {
        use serde_json::json;
        let (mut doc, frame) = constructed_frame();
        let id = frame.to_string();
        let mut history = History::new(20);
        let mut set = |doc: &mut Document, setting: serde_json::Value| {
            apply(
                doc,
                &mut history,
                json!({"op": "edit_export_setting", "target": id, "index": 0, "setting": setting}),
            );
        };
        set(&mut doc, json!({"format": "png", "scale": 1.0}));
        let (default, gaps) = exported(&doc, frame);
        assert_eq!(default.dimensions(), (101, 101));
        let corner = (100, 100);
        let shadow = default.get_pixel(corner.0, corner.1)[3];
        assert!(shadow < 255, "the page background is not added");
        assert_eq!(
            default.get_pixel(0, 0)[3],
            255,
            "visible frame fill is content"
        );
        assert!(gaps.is_empty());

        for background_type in ["SOLID", "GRID"] {
            set(
                &mut doc,
                json!({"format":"png", "scale":1.0, "background_type":background_type}),
            );
            let (image, gaps) = exported(&doc, frame);
            assert_eq!(
                image, default,
                "unsupported backgrounds do not alter the PNG"
            );
            assert!(
                gaps.contains("backgroundType not applied locally"),
                "{gaps}"
            );
        }

        doc.nodes
            .iter_mut()
            .find(|n| n.id == frame)
            .unwrap()
            .data
            .set("fillPaints", Val::Arr(Vec::new()));
        set(
            &mut doc,
            json!({"format":"png", "scale":1.0, "background_type":"TRANSPARENT"}),
        );
        let (transparent, gaps) = exported(&doc, frame);
        assert_eq!(
            transparent.get_pixel(0, 0)[3],
            0,
            "without a frame fill, page background remains transparent"
        );
        assert!(gaps.is_empty());
    }
}
