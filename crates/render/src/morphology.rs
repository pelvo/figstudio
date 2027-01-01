//! Dilates or erodes a layer's alpha by an ellipse: the spread of a drop shadow. The ellipse is
//! the device-pixel image of the spread circle, so a rounded silhouette keeps its curve.

/// Grows (`grow`) or shrinks the `width`×`height` alpha buffer by the ellipse with semi-axes
/// `rx` columns and `ry` rows. Its pixels are the lattice points with `(x/rx)² + (y/ry)² ≤ 1`,
/// so each rounded edge is offset exactly on the pixel grid. Pixels outside the buffer count as
/// transparent. Each row offset `dy` is one horizontal van Herk/Gil-Werman pass, so the cost is
/// `O((2·ry + 1)·width·height)`.
pub(crate) fn spread_alpha(
    alpha: &mut [u8],
    width: usize,
    height: usize,
    rx: usize,
    ry: usize,
    grow: bool,
) {
    if width == 0 || height == 0 {
        return;
    }
    let pick: fn(u8, u8) -> u8 = if grow { u8::max } else { u8::min };
    let identity = if grow { 0 } else { 255 };
    // A radius past the buffer covers the whole buffer already.
    let (rx, ry) = (rx.min(width), ry.min(height));
    let mut out = vec![identity; width * height];
    let mut horizontal = vec![0u8; width * height];
    for dy in -(ry as isize)..=(ry as isize) {
        let t = if ry == 0 { 0.0 } else { dy as f64 / ry as f64 };
        // The widest run of this row: the largest `w` with (w/rx)² + t² ≤ 1. The small
        // tolerance keeps a lattice point that lies exactly on the ellipse inside it.
        let reach = rx as f64 * (1.0 - t * t).max(0.0).sqrt();
        let w = (reach + 1e-9).floor() as usize;
        for (src, dst) in alpha
            .chunks_exact(width)
            .zip(horizontal.chunks_exact_mut(width))
        {
            dst.copy_from_slice(&running_extreme(src, w, pick));
        }
        for (y, out_row) in out.chunks_exact_mut(width).enumerate() {
            match usize::try_from(y as isize + dy) {
                Ok(source) if source < height => {
                    let row = &horizontal[source * width..(source + 1) * width];
                    for (o, h) in out_row.iter_mut().zip(row) {
                        *o = pick(*o, *h);
                    }
                }
                // A source row outside the buffer is transparent.
                _ => {
                    for o in out_row.iter_mut() {
                        *o = pick(*o, 0);
                    }
                }
            }
        }
    }
    alpha.copy_from_slice(&out);
}

/// `out[i]` is `pick` over `line[i - radius ..= i + radius]`, with pixels outside the line as 0.
fn running_extreme(line: &[u8], radius: usize, pick: fn(u8, u8) -> u8) -> Vec<u8> {
    if line.is_empty() {
        return Vec::new();
    }
    let window = 2 * radius + 1;
    let mut padded = vec![0u8; line.len() + 2 * radius];
    padded[radius..radius + line.len()].copy_from_slice(line);
    // `prefix` runs from the start of each window-sized block, `suffix` back from its end, so
    // any window straddles at most two blocks and is the pick of one suffix and one prefix.
    let mut prefix = padded.clone();
    let mut suffix = padded.clone();
    for j in 1..padded.len() {
        if j % window != 0 {
            prefix[j] = pick(prefix[j - 1], padded[j]);
        }
    }
    for j in (0..padded.len() - 1).rev() {
        if (j + 1) % window != 0 {
            suffix[j] = pick(suffix[j + 1], padded[j]);
        }
    }
    (0..line.len())
        .map(|i| pick(suffix[i], prefix[i + window - 1]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct(line: &[u8], radius: usize, pick: fn(u8, u8) -> u8) -> Vec<u8> {
        let len = line.len() as isize;
        (0..len)
            .map(|i| {
                (-(radius as isize)..=radius as isize)
                    .map(|d| match i + d {
                        j if (0..len).contains(&j) => line[j as usize],
                        _ => 0,
                    })
                    .reduce(pick)
                    .unwrap_or(0)
            })
            .collect()
    }

    #[test]
    fn van_herk_matches_a_direct_window_scan() {
        let mut seed = 7u32;
        let line: Vec<u8> = (0..97)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        for radius in [0, 1, 2, 5, 13, 96] {
            assert_eq!(
                running_extreme(&line, radius, u8::max),
                direct(&line, radius, u8::max),
                "max, radius {radius}"
            );
            assert_eq!(
                running_extreme(&line, radius, u8::min),
                direct(&line, radius, u8::min),
                "min, radius {radius}"
            );
        }
    }

    #[test]
    fn dilating_a_point_by_a_disc_gives_the_lattice_disc() {
        // Radius 1 is a plus of five pixels; radius 2 is the thirteen lattice points with
        // x² + y² ≤ 4. The square corner (5, 4) at distance √5 must stay out of radius 2.
        let mut plus = vec![0u8; 7 * 7];
        plus[3 * 7 + 3] = 255;
        spread_alpha(&mut plus, 7, 7, 1, 1, true);
        assert_eq!(plus.iter().filter(|&&a| a == 255).count(), 5);
        assert_eq!(plus[2 * 7 + 2], 0, "a diagonal neighbour is past radius 1");

        let mut disc = vec![0u8; 9 * 9];
        disc[4 * 9 + 4] = 255;
        spread_alpha(&mut disc, 9, 9, 2, 2, true);
        assert_eq!(disc.iter().filter(|&&a| a == 255).count(), 13);
        assert_eq!(disc[4 * 9 + 6], 255, "(2, 0) is on the disc edge");
        assert_eq!(disc[5 * 9 + 6], 0, "(2, 1) is past the rounded edge");
        assert_eq!(disc[5 * 9 + 5], 255, "(1, 1) is inside");
    }

    #[test]
    fn an_ellipse_is_wider_across_than_along() {
        let mut dot = vec![0u8; 9 * 9];
        dot[4 * 9 + 4] = 255;
        spread_alpha(&mut dot, 9, 9, 3, 1, true);
        // Row offset 0 spans ±3; rows ±1 span nothing beyond the centre column.
        assert_eq!(dot.iter().filter(|&&a| a == 255).count(), 7 + 1 + 1);
    }

    #[test]
    fn eroding_a_block_by_a_disc_keeps_its_core() {
        let mut block = vec![255u8; 5 * 5];
        spread_alpha(&mut block, 5, 5, 1, 1, false);
        // The plus of a pixel must be inside the buffer and opaque, so the core is 3×3.
        assert_eq!(block.iter().filter(|&&a| a == 255).count(), 3 * 3);
    }
}
