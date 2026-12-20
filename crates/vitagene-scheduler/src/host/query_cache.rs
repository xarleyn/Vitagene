//! Lossless storage for completed query replies. Retries must never resample
//! the world or fall out of the FIFO sooner because a field page was large.

use vitagene_protocol::dto::FIELD_TILE_VALUES;
use vitagene_protocol::sim_v2_queries::{
    FieldTileDataV1, SimV2QueryReply, SimV2QueryReplyBodyV1::Result as QueryResult,
    SimV2QueryResultV1::FieldTiles,
};

pub(super) struct CachedQueryReply {
    // Field pages keep all original metadata, including the snapshot and
    // cursor. Only their tile arrays are moved into a private representation.
    reply: SimV2QueryReply,
    tiles: Box<[CachedTile]>,
}

impl CachedQueryReply {
    pub(super) fn capture(reply: &mut SimV2QueryReply) -> Self {
        let QueryResult(FieldTiles(field)) = &mut reply.body else {
            return Self {
                reply: reply.clone(),
                tiles: Box::default(),
            };
        };
        // Clone metadata without allocating a second uncompressed field page.
        let tiles = std::mem::take(&mut field.tiles);
        let metadata = field.clone();
        field.tiles = tiles;
        let tiles = field.tiles.iter().map(CachedTile::pack).collect();
        Self {
            reply: SimV2QueryReply {
                body: QueryResult(FieldTiles(metadata)),
                ..*reply
            },
            tiles,
        }
    }

    pub(super) fn revision(&self) -> u64 {
        self.reply.revision
    }

    pub(super) fn replay(&self) -> SimV2QueryReply {
        let mut reply = self.reply.clone();
        if let QueryResult(FieldTiles(field)) = &mut reply.body {
            field.tiles = self.tiles.iter().map(CachedTile::unpack).collect();
        }
        reply
    }
}

struct CachedTile {
    chunk_x: i32,
    chunk_y: i32,
    values: TileValues,
}

impl CachedTile {
    fn pack(tile: &FieldTileDataV1) -> Self {
        Self {
            chunk_x: tile.chunk_x,
            chunk_y: tile.chunk_y,
            values: TileValues::pack(&tile.values_q16_16),
        }
    }

    fn unpack(&self) -> FieldTileDataV1 {
        FieldTileDataV1 {
            chunk_x: self.chunk_x,
            chunk_y: self.chunk_y,
            values_q16_16: self.values.unpack(),
        }
    }
}

type Run = (u32, i32);

enum TileValues {
    Constant(i32),
    Runs(Box<[Run]>),
    Raw(Box<[i32]>),
}

impl TileValues {
    fn pack(values: &[i32]) -> Self {
        // Only validated tiles reach the cache. Cap the run payload at the
        // raw tile size even for highly variable or alternating field values.
        debug_assert_eq!(values.len(), FIELD_TILE_VALUES);
        let mut runs = Vec::new();
        for run in values.chunk_by(|a, b| a == b) {
            if run.len() == FIELD_TILE_VALUES {
                return Self::Constant(run[0]);
            }
            if (runs.len() + 1) * size_of::<Run>() >= size_of_val(values) {
                return Self::Raw(values.into());
            }
            runs.push((run.len() as u32, run[0]));
        }
        Self::Runs(runs.into_boxed_slice())
    }

    fn unpack(&self) -> Vec<i32> {
        match self {
            Self::Constant(value) => vec![*value; FIELD_TILE_VALUES],
            Self::Raw(values) => values.to_vec(),
            Self::Runs(runs) => {
                let mut values = Vec::with_capacity(FIELD_TILE_VALUES);
                for &(len, value) in runs {
                    values.resize(values.len() + len as usize, value);
                }
                debug_assert_eq!(values.len(), FIELD_TILE_VALUES);
                values
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host_query_cache_tests.rs"]
mod tests;
