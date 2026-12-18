//! Figma's seven image adjustments (`paintFilter`) applied to decoded pixels.
//!
//! shortcut: Figma does not publish these equations, so each one is an estimate of its
//! direction and rough strength, and the adjusted paint stays counted as approximated. The
//! copy is rebuilt for every frame that draws the paint; cache it in `Images` if large
//! adjusted images make frames slow.

use figstudio_fig::Val;
use vello_cpu::peniko::ImageAlphaType;
use vello_cpu::{PixelMetadata, Pixmap};

/// The adjustments of one image paint, each in -1..=1 where 0 leaves the image unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Adjust {
    exposure: f32,
    contrast: f32,
    saturation: f32,
    temperature: f32,
    tint: f32,
    highlights: f32,
    shadows: f32,
}

impl Adjust {
    /// The adjustments set on an IMAGE paint, or `None` when none is set to a value other
    /// than zero. Figma stores its saturation as `vibrance`.
    pub(crate) fn of(paint: &Val) -> Option<Self> {
        let filter = paint.get("paintFilter")?;
        let get = |key: &str| filter.num(key).unwrap_or(0.0).clamp(-1.0, 1.0);
        let adjust = Adjust {
            exposure: get("exposure"),
            contrast: get("contrast"),
            saturation: get("vibrance"),
            temperature: get("temperature"),
            tint: get("tint"),
            highlights: get("highlights"),
            shadows: get("shadows"),
        };
        (adjust != Adjust::default()).then_some(adjust)
    }

    /// A copy of `src` (straight-alpha RGBA8) with the adjustments applied to its colour.
    pub(crate) fn apply(&self, src: &Pixmap) -> Pixmap {
        let mut data = src.data_as_u8_slice().to_vec();
        for px in data.as_chunks_mut::<4>().0 {
            let rgb = self.pixel([px[0], px[1], px[2]]);
            px[..3].copy_from_slice(&rgb);
        }
        let meta = PixelMetadata {
            may_have_transparency: true,
            alpha_type: ImageAlphaType::Alpha,
        };
        Pixmap::from_parts(data, src.width(), src.height(), meta)
    }

    fn pixel(&self, rgb: [u8; 3]) -> [u8; 3] {
        let mut c = rgb.map(|v| f32::from(v) / 255.0);
        // Exposure: a power of two per unit, so +1 doubles the light and -1 halves it.
        let gain = 2f32.powf(self.exposure);
        c = c.map(|v| v * gain);
        // Contrast: stretch or squeeze around mid grey.
        c = c.map(|v| (v - 0.5) * (1.0 + self.contrast) + 0.5);
        // Temperature moves red against blue; tint moves green against magenta.
        c[0] += 0.1 * self.temperature + 0.05 * self.tint;
        c[2] += -0.1 * self.temperature + 0.05 * self.tint;
        c[1] -= 0.1 * self.tint;
        let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        // Saturation: move every channel away from (or towards) the luma.
        let y = luma(c.map(|v| v.clamp(0.0, 1.0)));
        c = c.map(|v| y + (v - y) * (1.0 + self.saturation));
        // Highlights and shadows: lift or drop each channel by an amount weighted to the
        // bright or dark end of the image.
        let y = y.clamp(0.0, 1.0);
        for v in &mut c {
            *v += band(self.highlights, y, *v);
            *v += band(self.shadows, 1.0 - y, *v);
        }
        c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

/// How far to move a channel at `value` for an adjustment of `amount` in a band of weight
/// `weight` (0..=1): up towards white when positive, down towards black when negative.
fn band(amount: f32, weight: f32, value: f32) -> f32 {
    let room = if amount > 0.0 { 1.0 - value } else { value };
    amount * 0.5 * weight * room
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adjust(key: &str, value: f32) -> Adjust {
        let mut a = Adjust::default();
        match key {
            "exposure" => a.exposure = value,
            "contrast" => a.contrast = value,
            "vibrance" => a.saturation = value,
            "temperature" => a.temperature = value,
            "tint" => a.tint = value,
            "highlights" => a.highlights = value,
            _ => a.shadows = value,
        }
        a
    }

    #[test]
    fn zero_adjustments_are_neutral() {
        let neutral = Val::Obj(figstudio_fig::Obj::new());
        assert_eq!(Adjust::of(&neutral), None);
    }

    #[test]
    fn each_adjustment_moves_a_pixel_in_its_direction() {
        let warm = [200, 100, 50];
        assert!(
            adjust("exposure", 0.5)
                .pixel(warm)
                .iter()
                .zip(warm)
                .all(|(a, b)| *a > b)
        );
        assert!(
            adjust("exposure", -0.5)
                .pixel(warm)
                .iter()
                .zip(warm)
                .all(|(a, b)| *a < b)
        );
        assert_eq!(
            adjust("contrast", 0.5).pixel([128, 128, 128]),
            [128, 128, 128]
        );
        let grey = adjust("vibrance", -1.0).pixel(warm);
        assert!(grey[0].abs_diff(grey[1]) <= 1 && grey[1].abs_diff(grey[2]) <= 1);
        let t = adjust("temperature", 0.5).pixel([128, 128, 128]);
        assert!(t[0] > 128 && t[2] < 128);
        let m = adjust("tint", 0.5).pixel([128, 128, 128]);
        assert!(m[1] < m[0] && m[1] < m[2]);
    }
}
