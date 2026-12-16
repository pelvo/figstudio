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
    for job in jobs {
        let path = format!("{}.{}", job.name, job.format.extension());
        let (data, gaps) = crate::export_bytes(images.clone(), doc, source, job.root, job.format)?;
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
        if !gaps.is_empty() {
            *notes.entry(gaps).or_insert(0usize) += 1;
        }
    }
    let gaps = notes
        .into_iter()
        .map(|(message, count)| format!("{count} × {message}"))
        .collect::<Vec<_>>()
        .join(", ");
    Ok((archive.finish()?.into_inner(), gaps))
}
