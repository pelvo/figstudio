//! JPEG export. JPEG has no alpha, so transparent areas are flattened onto white.

use anyhow::Context;
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};

/// JPEG quality for exported pages (0-100). Figma's own default is in this range.
const QUALITY: u8 = 92;

/// Encodes premultiplied RGBA8 `pixels` (`width` x `height`, as vello stores a frame) as a
/// JPEG on a white background. Over white, a premultiplied channel `c` with alpha `a` comes
/// out as `c + (255 - a)`, so no unpremultiply is needed.
pub fn encode_over_white(pixels: &[u8], width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
    let expected = width as usize * height as usize * 4;
    anyhow::ensure!(
        pixels.len() == expected,
        "the picture has {} bytes, expected {expected}",
        pixels.len()
    );
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for px in pixels.as_chunks::<4>().0 {
        let white = 255 - px[3];
        for &c in &px[..3] {
            rgb.push(c.saturating_add(white));
        }
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, QUALITY)
        .encode(&rgb, width, height, ExtendedColorType::Rgb8)
        .context("encode the JPEG")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::encode_over_white;

    /// Decodes a JPEG back to RGB8 pixels.
    fn decode(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8();
        (img.width(), img.height(), img.into_raw())
    }

    #[test]
    fn transparent_pixels_come_out_white_and_opaque_ones_keep_their_colour() {
        // Left half opaque red (premultiplied = unchanged), right half fully transparent.
        let (w, h) = (32u32, 16u32);
        let mut px = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                px.extend_from_slice(if x < w / 2 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 0, 0]
                });
            }
        }
        let (dw, dh, rgb) = decode(&encode_over_white(&px, w, h).unwrap());
        assert_eq!((dw, dh), (w, h));
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 3) as usize;
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        // JPEG is lossy: compare with a tolerance.
        let near =
            |got: [u8; 3], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) < 12);
        assert!(near(at(4, 8), [255, 0, 0]), "opaque red: {:?}", at(4, 8));
        assert!(
            near(at(28, 8), [255, 255, 255]),
            "transparent is white: {:?}",
            at(28, 8)
        );
    }

    #[test]
    fn a_half_transparent_pixel_blends_towards_white() {
        // Premultiplied (128, 0, 0, 128) is 50% red over white: (255, 127, 127).
        let (dw, dh, rgb) = decode(&encode_over_white(&[128, 0, 0, 128].repeat(64), 8, 8).unwrap());
        assert_eq!((dw, dh), (8, 8));
        let i = 0usize;
        assert!(rgb[i] > 245, "red stays high: {}", rgb[i]);
        assert!(
            (rgb[i + 1] as i32 - 127).abs() < 12,
            "green: {}",
            rgb[i + 1]
        );
        assert!((rgb[i + 2] as i32 - 127).abs() < 12, "blue: {}", rgb[i + 2]);
    }

    #[test]
    fn a_buffer_of_the_wrong_size_is_an_error_not_a_panic() {
        assert!(encode_over_white(&[0; 7], 2, 1).is_err());
    }
}
