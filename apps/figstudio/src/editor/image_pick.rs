//! A file chosen for one paint. Keep the request on its originating tab so closing the file
//! drops the result and switching files never applies it to a different document.

use std::sync::{Arc, mpsc};

use figstudio_fig::{Guid, MAX_CHUNK_BYTES, edit::PaintSlot};

use crate::tab::Tab;

const FORMATS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];

pub(crate) struct ImagePick {
    targets: Vec<Guid>,
    slot: PaintSlot,
    index: usize,
    revision: u64,
    result: mpsc::Receiver<Result<Vec<u8>, String>>,
}

pub(super) fn choose(tab: &mut Tab, ids: &[Guid], slot: PaintSlot, index: usize) {
    let (send, result) = mpsc::channel();
    let finish = move |bytes: Result<Vec<u8>, String>| {
        let _ = send.send(bytes.and_then(validate));
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Image", FORMATS)
            .pick_file()
        else {
            return;
        };
        crate::worker::spawn_task(move || finish(read(&path)));
    }
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        if let Some(handle) = rfd::AsyncFileDialog::new()
            .add_filter("Image", FORMATS)
            .pick_file()
            .await
        {
            let file = handle.inner();
            let bytes = crate::web::read_slice(file, 0, file.size() as u64, MAX_CHUNK_BYTES).await;
            crate::worker::spawn_task(move || finish(bytes));
        }
    });
    tab.image_pick = Some(ImagePick {
        targets: ids.to_vec(),
        slot,
        index,
        revision: tab.doc.revision,
        result,
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn read(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take(MAX_CHUNK_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|e| format!("Cannot read image: {e}"))?;
    Ok(bytes)
}

fn validate(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_CHUNK_BYTES {
        return Err("Image exceeds the document's chunk size limit".into());
    }
    image::load_from_memory(&bytes).map_err(|e| format!("Cannot open image: {e}"))?;
    Ok(bytes)
}

pub(crate) fn poll(ctx: &egui::Context, tab: &mut Tab) {
    let Some(pick) = &tab.image_pick else { return };
    let bytes = match pick.result.try_recv() {
        Err(mpsc::TryRecvError::Empty) => {
            // Browser workers cannot wake egui directly.
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
            return;
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            tab.image_pick = None;
            return;
        }
        Ok(bytes) => bytes,
    };
    let result = bytes.and_then(|bytes| {
        if tab.doc.revision != pick.revision {
            return Err("The document changed while choosing an image. Choose it again.".into());
        }
        figstudio_fig::edit::ops::set_paint_image(
            Arc::make_mut(&mut tab.doc),
            &mut tab.history,
            &pick.targets,
            pick.slot,
            pick.index,
            bytes,
        )
        .map_err(|e| e.to_string())
    });
    tab.image_pick = None;
    if super::record_tab_error(tab, result).is_some() {
        tab.gradient = None;
        tab.sync_unsaved();
        tab.motion_preview = None;
    }
}
