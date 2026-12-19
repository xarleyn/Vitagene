use super::*;

/// Number of tiles covered by an inclusive chunk range (for UI validation/tests).
pub(crate) fn field_range_tile_count(range: &FieldTileRangeV1) -> u64 {
    let width = i64::from(range.max_chunk_x) - i64::from(range.min_chunk_x) + 1;
    let height = i64::from(range.max_chunk_y) - i64::from(range.min_chunk_y) + 1;
    if width <= 0 || height <= 0 {
        return 0;
    }
    (width as u64).saturating_mul(height as u64)
}
