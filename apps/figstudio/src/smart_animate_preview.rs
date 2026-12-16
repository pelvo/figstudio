//! Smart Animate on the Preview canvas: the composite frame of a `SMART_ANIMATE` transition
//! (`figstudio_render::smart_animate`), drawn by a worker thread at the transition's progress.
//! The canvas shows the newest finished frame and asks for the next one only once the last is
//! back, so a fast transition drops frames instead of queueing them.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use egui::{Context, TextureHandle, TextureId};
use figstudio_fig::{Document, Guid};
use figstudio_render::Renderer;
use figstudio_render::images::Images;
use figstudio_render::kurbo;
use figstudio_render::smart_animate::{self, Plan};

use crate::source::Source;

/// Longest side of a composite frame, in pixels.
// shortcut: a screen zoomed past this many pixels is drawn smaller and stretched to its
// frame; upgrade: draw the composite in tiles like the canvas does.
const MAX_SIDE: f64 = 2048.0;

/// Rounds of reading the images a lazily opened document still needs, then drawing again.
const IMAGE_ROUNDS: usize = 6;

/// A composite frame: its picture and how many layers it draws as an estimate.
pub struct Composite {
    pub image: egui::ColorImage,
    pub approximated: usize,
}

/// The Smart Animate of one running transition: asks the worker for frames and shows the newest.
pub struct Smart {
    from: Guid,
    to: Guid,
    /// Asks the worker for a frame at a progress and scale; dropping it ends the worker.
    ask: Sender<(f64, f32)>,
    /// Each finished frame: its progress and scale, and the composite (`None` when the screens
    /// have no bounds or the frame is too large).
    frames: Receiver<(f64, f32, Option<Composite>)>,
    /// Progress and scale of the frame asked for and not back yet.
    waiting: Option<(f64, f32)>,
    /// Progress and scale of the frame back last.
    shown: Option<(f64, f32)>,
    /// The composite shown and its approximated count. `None` until one is back, and when the
    /// last frame could not be drawn: the tiles play the transition then.
    texture: Option<(TextureHandle, usize)>,
}

impl Smart {
    /// The Smart Animate from screen `from` to screen `to`. Its worker starts at once and draws
    /// the frames asked for.
    pub fn new(
        doc: Arc<Document>,
        from: Guid,
        to: Guid,
        source: Option<Source>,
        images: Images,
    ) -> Self {
        let (ask, jobs) = channel();
        let (send, frames) = channel();
        crate::worker::spawn_task(move || {
            draw_frames(&doc, from, to, source, images, &jobs, &send)
        });
        Smart {
            from,
            to,
            ask,
            frames,
            waiting: None,
            shown: None,
            texture: None,
        }
    }

    /// Whether this is the Smart Animate of the transition from `from` to `to`.
    pub fn is_for(&self, from: Guid, to: Guid) -> bool {
        self.from == from && self.to == to
    }

    /// Takes the newest finished frame, then asks for one at `progress` and `scale` (output
    /// pixels per unit) unless the worker is still busy or already has that frame.
    pub fn update(&mut self, ctx: &Context, progress: f64, scale: f32) {
        while let Ok((done_progress, done_scale, composite)) = self.frames.try_recv() {
            self.waiting = None;
            self.texture = composite.map(|c| {
                let texture = match self.texture.take() {
                    Some((mut texture, _)) => {
                        texture.set(c.image, egui::TextureOptions::LINEAR);
                        texture
                    }
                    None => {
                        ctx.load_texture("smart-animate", c.image, egui::TextureOptions::LINEAR)
                    }
                };
                (texture, c.approximated)
            });
            self.shown = Some((done_progress, done_scale));
        }
        let want = (progress, scale);
        if self.waiting.is_none() && self.shown != Some(want) && self.ask.send(want).is_ok() {
            self.waiting = Some(want);
        }
    }

    /// The composite to draw, with its approximated count.
    pub fn drawn(&self) -> Option<(TextureId, usize)> {
        self.texture
            .as_ref()
            .map(|(texture, approximated)| (texture.id(), *approximated))
    }

    /// The progress and scale of the last frame back.
    #[cfg(test)]
    pub fn shown(&self) -> Option<(f64, f32)> {
        self.shown
    }
}

/// Output pixels per unit for a composite of `bounds` when the canvas shows `per_unit` of them
/// (the zoom times the pixels per point), capped at [`MAX_SIDE`] on the longest side.
pub fn scale_for(bounds: kurbo::Rect, per_unit: f64) -> f32 {
    let longest = bounds.width().max(bounds.height()).max(1.0);
    per_unit.min(MAX_SIDE / longest) as f32
}

/// The composite of `plan` at `progress`, `scale` output pixels per unit. Images a lazily
/// opened document still needs are read from `source` into `images`, and the frame drawn
/// again. `None` when a screen has no bounds or the frame is too large.
pub fn composite(
    renderer: &mut Renderer,
    doc: &Document,
    plan: &Plan,
    progress: f64,
    scale: f64,
    source: Option<&Source>,
    images: &Images,
) -> Option<Composite> {
    let mut frame = smart_animate::render(renderer, doc, plan, progress, scale)?;
    for _ in 0..IMAGE_ROUNDS {
        if frame.wanted.is_empty() {
            break;
        }
        for want in &frame.wanted {
            match source.and_then(|s| s.read(&want.entry).ok()) {
                Some(bytes) => {
                    images.insert_encoded(&want.key, &bytes, want.level);
                }
                None => images.fail(&want.key, want.level),
            }
        }
        frame = smart_animate::render(renderer, doc, plan, progress, scale)?;
    }
    let size = [
        usize::from(frame.pixmap.width()),
        usize::from(frame.pixmap.height()),
    ];
    let image = egui::ColorImage::from_rgba_premultiplied(size, frame.pixmap.data_as_u8_slice());
    Some(Composite {
        image,
        approximated: frame.stats.smart_animate_approximated,
    })
}

/// The worker: draws the composite for the newest progress and scale asked for, until the
/// Smart Animate is dropped.
fn draw_frames(
    doc: &Document,
    from: Guid,
    to: Guid,
    source: Option<Source>,
    images: Images,
    jobs: &Receiver<(f64, f32)>,
    send: &Sender<(f64, f32, Option<Composite>)>,
) {
    let plan = smart_animate::plan(doc, from, to);
    let mut renderer = crate::renderer(images.clone());
    // Not `recv`: in the browser this runs on a pool thread, which must keep doing pool work.
    while let Some((progress, scale)) = crate::worker::next_job(jobs) {
        let composite = composite(
            &mut renderer,
            doc,
            &plan,
            progress,
            f64::from(scale),
            source.as_ref(),
            &images,
        );
        if send.send((progress, scale, composite)).is_err() {
            break;
        }
    }
}
