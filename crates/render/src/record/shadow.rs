//! A blended whole-layer shadow needs the same source twice but only one document walk.
use super::{
    Affine, BezPath, BlendMode, Canvas, Cmd, Fill, Filter, Layer, PaintType, Rect, path_bytes,
};

// Bound retained commands and replay work across the walk. Only one capture can be active.
const CAPTURE_BYTES: usize = 2 * 1024 * 1024;
const WALK_BYTES: usize = 16 * 1024 * 1024;

struct Capture {
    mode: BlendMode,
    world: Affine,
    reach: f64,
    merged: Filter,
    clip: Option<(BezPath, Affine)>,
    commands: Vec<Cmd>,
    bytes: usize,
}

impl Capture {
    fn replay(&self, target: &mut dyn Canvas) {
        target.set_transform(self.world);
        for cmd in &self.commands {
            cmd.draw(target, Affine::IDENTITY);
        }
    }
}

pub(crate) struct Drawing<'a> {
    target: &'a mut dyn Canvas,
    capture: Option<Box<Capture>>,
    remaining: usize,
    streaming: usize,
}

impl<'a> Drawing<'a> {
    pub(crate) fn new(target: &'a mut dyn Canvas) -> Self {
        Self {
            target,
            capture: None,
            remaining: WALK_BYTES,
            streaming: 0,
        }
    }

    pub(crate) fn begin_shadow(
        &mut self,
        mode: BlendMode,
        world: Affine,
        reach: f64,
        merged: Filter,
        clip: Option<&(BezPath, Affine)>,
    ) -> bool {
        if self.capture.is_some() || self.streaming != 0 || self.remaining == 0 {
            return false;
        }
        let bytes = clip.map_or(0, |(path, _)| path_bytes(path));
        if bytes > self.remaining.min(CAPTURE_BYTES) {
            return false;
        }
        self.remaining -= bytes;
        self.capture = Some(Box::new(Capture {
            mode,
            world,
            reach,
            merged,
            clip: clip.cloned(),
            commands: Vec::new(),
            bytes,
        }));
        true
    }

    /// On overflow, flush even an unbalanced prefix inside the original merged filter.
    /// Subsequent commands close those open layers directly on the destination.
    fn reserve(&mut self, heap: usize) -> bool {
        let Some(capture) = self.capture.as_mut() else {
            return false;
        };
        let cost = (2 * size_of::<Cmd>()).saturating_add(heap);
        if cost <= self.remaining && cost <= CAPTURE_BYTES - capture.bytes {
            self.remaining -= cost;
            capture.bytes += cost;
            return true;
        }
        if let Some(capture) = self.capture.take() {
            self.streaming = push_filter(
                self.target,
                capture.clip.as_ref(),
                capture.world,
                capture.merged.clone(),
                capture.reach,
            );
            capture.replay(self.target);
        }
        false
    }

    fn emit(&mut self, cmd: Cmd) {
        if self.capture.is_some()
            && self.reserve(cmd.heap_bytes())
            && let Some(capture) = &mut self.capture
        {
            capture.commands.push(cmd);
        } else {
            cmd.draw(self.target, Affine::IDENTITY);
        }
    }

    fn path(
        &mut self,
        path: &BezPath,
        command: impl FnOnce(BezPath) -> Cmd,
        direct: impl FnOnce(&mut dyn Canvas, &BezPath),
    ) {
        if self.reserve(path_bytes(path))
            && let Some(capture) = &mut self.capture
        {
            capture.commands.push(command(path.clone()));
        } else {
            direct(self.target, path);
        }
    }

    /// Returns false when the merged filter had to be used instead.
    pub(crate) fn end_shadow(&mut self, only: Filter) -> bool {
        let Some(capture) = self.capture.take() else {
            for _ in 0..self.streaming {
                self.target.pop_layer();
            }
            self.streaming = 0;
            return false;
        };
        self.target.set_transform(capture.world);
        self.target.push_blend_layer(capture.mode);
        let layers = push_filter(
            self.target,
            capture.clip.as_ref(),
            capture.world,
            only,
            capture.reach,
        );
        capture.replay(self.target);
        for _ in 0..=layers {
            self.target.pop_layer();
        }
        // Children blend against the group's own backdrop, as in the merged filter.
        self.target.set_transform(capture.world);
        self.target.push_blend_layer(BlendMode::default());
        capture.replay(self.target);
        self.target.pop_layer();
        true
    }
}

pub(crate) fn push_filter(
    rc: &mut dyn Canvas,
    clip: Option<&(BezPath, Affine)>,
    world: Affine,
    filter: Filter,
    reach: f64,
) -> usize {
    if let Some((path, at)) = clip {
        rc.set_transform(*at);
        rc.set_fill_rule(Fill::NonZero);
        rc.push_clip_layer(path);
    }
    rc.set_transform(world);
    rc.push_filter_layer(filter, reach);
    1 + usize::from(clip.is_some())
}

impl Canvas for Drawing<'_> {
    fn set_transform(&mut self, t: Affine) {
        if self.capture.is_none() {
            self.target.set_transform(t);
        } else {
            self.emit(Cmd::Transform(t));
        }
    }
    fn set_paint(&mut self, paint: PaintType) {
        if self.capture.is_none() {
            self.target.set_paint(paint);
        } else {
            self.emit(Cmd::Paint(paint));
        }
    }
    fn set_paint_transform(&mut self, t: Affine) {
        self.emit(Cmd::PaintTransform(t));
    }
    fn set_fill_rule(&mut self, rule: Fill) {
        self.emit(Cmd::FillRule(rule));
    }
    fn set_blend_mode(&mut self, mode: BlendMode) {
        self.emit(Cmd::Blend(mode));
    }
    fn fill_path(&mut self, path: &BezPath) {
        self.path(path, |p| Cmd::Fill(p, Rect::ZERO), |rc, p| rc.fill_path(p));
    }
    fn fill_rect(&mut self, rect: &Rect) {
        self.emit(Cmd::FillRect(*rect, Rect::ZERO));
    }
    fn push_clip_layer(&mut self, path: &BezPath) {
        self.path(
            path,
            |p| Cmd::Push(Layer::Clip(p), Rect::ZERO, 0),
            |rc, p| rc.push_clip_layer(p),
        );
    }
    fn push_clip_path(&mut self, path: &BezPath) {
        self.path(
            path,
            |p| Cmd::Push(Layer::ClipPath(p), Rect::ZERO, 0),
            |rc, p| rc.push_clip_path(p),
        );
    }
    fn pop_clip(&mut self) {
        self.emit(Cmd::PopClip);
    }
    fn push_opacity_layer(&mut self, opacity: f32) {
        self.emit(Cmd::Push(Layer::Opacity(opacity), Rect::ZERO, 0));
    }
    fn push_blend_layer(&mut self, mode: BlendMode) {
        self.emit(Cmd::Push(Layer::Blend(mode), Rect::ZERO, 0));
    }
    fn push_filter_layer(&mut self, filter: Filter, reach: f64) {
        if self.capture.is_none() {
            self.target.push_filter_layer(filter, reach);
        } else {
            self.emit(Cmd::Push(Layer::Filter(filter, reach), Rect::ZERO, 0));
        }
    }
    fn pop_layer(&mut self) {
        self.emit(Cmd::Pop);
    }
    fn full(&self) -> bool {
        self.target.full()
    }
    fn full_images(&self) -> bool {
        self.target.full_images()
    }
    fn image_source(&mut self, pixmap: &super::Arc<super::Pixmap>, hash: &str) {
        self.target.image_source(pixmap, hash);
    }
}
