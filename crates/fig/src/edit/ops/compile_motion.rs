//! Motion keyframe [`EditOp`]s: set and delete keyframes of existing tracks.

use crate::edit::{GuidAlloc, Txn, keyframes};
use crate::{Document, FigError, Guid};

use super::EditOp;

pub(super) fn compile_motion_op(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    op: &EditOp,
    created_ids: &mut Vec<Guid>,
) -> Result<(), FigError> {
    match op {
        EditOp::SetKeyframe {
            track,
            time_us,
            value,
            easing,
        } => created_ids.extend(keyframes::set(
            doc, txn, alloc, *track, *time_us, *value, *easing,
        )?),
        EditOp::SetKeyframeVector {
            track,
            time_us,
            x,
            y,
        } => keyframes::set_vector(doc, txn, *track, *time_us, *x, *y)?,
        EditOp::InsertKeyframeVector {
            track,
            time_us,
            x,
            y,
        } => created_ids.push(keyframes::insert_vector(
            doc, txn, alloc, *track, *time_us, *x, *y,
        )?),
        EditOp::DeleteKeyframe { track, time_us } => {
            keyframes::delete(doc, txn, *track, *time_us)?;
        }
        EditOp::MoveKeyframe {
            track,
            time_us,
            new_time_us,
        } => keyframes::move_time(doc, txn, *track, *time_us, *new_time_us)?,
        _ => return Err(FigError::malformed("not a motion op")),
    }
    Ok(())
}
