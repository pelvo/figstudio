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
}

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
            let format = match setting.format.as_str() {
                "jpg" => ExportFormat::Jpeg(scale),
                "png" => ExportFormat::Png(scale),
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
            jobs.push(Job { root, name, format });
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
    fn unknown_formats_stay_unsupported() {
        let (doc, motion, _) = fixture();
        let mut tiff = row(&doc, motion, "MP4");
        tiff.set("imageType", Val::Enum(intern("TIFF")));
        assert!(spec(&tiff).is_none());
    }
}
