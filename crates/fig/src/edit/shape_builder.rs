use kurbo::{BezPath, Shape};

use crate::FigError;
use crate::edit::vector_net::BooleanOp;

/// One non-empty area with a distinct inside/outside relationship to the input shapes.
#[derive(Clone, Debug)]
pub struct Region {
    /// Bit `i` is set when this region lies inside outline `i`.
    pub mask: usize,
    pub outline: BezPath,
}

/// Returns the first region containing a page-space point, for pointer hit selection.
pub fn region_at(regions: &[Region], point: kurbo::Point) -> Option<usize> {
    regions
        .iter()
        .position(|region| region.outline.contains(point))
}

/// Unions selected regions into one closed outline; an empty selection is rejected.
pub fn merge_regions(regions: &[Region], selected: &[usize]) -> Result<BezPath, FigError> {
    let outlines: Vec<_> = selected
        .iter()
        .filter_map(|&index| regions.get(index).map(|region| region.outline.clone()))
        .collect();
    if outlines.len() != selected.len() || outlines.is_empty() {
        return Err(FigError::malformed(
            "shape builder needs at least one valid selected region",
        ));
    }
    crate::edit::outline::combine(BooleanOp::Union, &outlines)
}

/// Splits up to eight outlines into the non-empty regions induced by their boundaries.
pub fn induced_regions(outlines: &[BezPath]) -> Result<Vec<Region>, FigError> {
    if outlines.is_empty() || outlines.len() > 8 {
        return Err(FigError::malformed(
            "shape builder needs between one and eight closed outlines",
        ));
    }
    let full_mask = (1usize << outlines.len()) - 1;
    let mut regions = Vec::new();
    for mask in 1..=full_mask {
        let inside: Vec<_> = outlines
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, outline)| outline.clone())
            .collect();
        let outside: Vec<_> = outlines
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) == 0)
            .map(|(_, outline)| outline.clone())
            .collect();
        let intersection = crate::edit::outline::combine(BooleanOp::Intersect, &inside)?;
        let outline = if outside.is_empty() {
            intersection
        } else {
            crate::edit::outline::combine(
                BooleanOp::Subtract,
                &[
                    intersection,
                    crate::edit::outline::combine(BooleanOp::Union, &outside)?,
                ],
            )?
        };
        if !outline.elements().is_empty() {
            regions.extend(
                crate::edit::outline::components(&outline)?
                    .into_iter()
                    .map(|outline| Region { mask, outline }),
            );
        }
    }
    Ok(regions)
}
