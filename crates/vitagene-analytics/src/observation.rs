//! Pure observation inputs for analytics. These types do not depend on
//! simulation crates; callers project the living world into them.

use std::collections::BTreeMap;

use vitagene_core::{CellId, Fx, GenomeId, OrganismId, Tick};

/// Snapshot of one living cell, observable from outside the simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellObservation {
    /// Stable cell identifier.
    pub cell_id: CellId,
    /// Interned genome carried by the cell.
    pub genome_id: GenomeId,
    /// Computed connected-component (organism) identifier.
    pub organism_id: OrganismId,
    /// Lineage birth depth of the cell's genome (founder = 0).
    pub birth_depth: u32,
    /// Current cell energy in Q16.16 fixed point.
    pub energy: Fx,
    /// Cell age in ticks.
    pub age: u64,
    /// Opaque behavior/morphology tag supplied by the caller (analytics
    /// never interprets it as a hardcoded species).
    pub kind: u16,
}

/// One named environmental field total, in Q16.16 fixed point.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FieldTotal {
    /// Caller-defined field identifier.
    pub field_id: u16,
    /// Total amount of the field across the world.
    pub total: Fx,
}

/// Borrowed world observation at a single tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldObservation<'a> {
    /// Tick of the observation.
    pub tick: Tick,
    /// Living cells observed at this tick.
    pub cells: &'a [CellObservation],
    /// Optional field totals; may be empty.
    pub field_totals: &'a [FieldTotal],
}

impl<'a> WorldObservation<'a> {
    /// Creates an observation without field totals.
    pub const fn new(tick: Tick, cells: &'a [CellObservation]) -> Self {
        Self {
            tick,
            cells,
            field_totals: &[],
        }
    }

    /// Adds borrowed field totals.
    pub const fn with_field_totals(mut self, field_totals: &'a [FieldTotal]) -> Self {
        self.field_totals = field_totals;
        self
    }

    /// Borrows an owned [`PopulationSample`] as an observation.
    pub fn from_sample(sample: &'a PopulationSample) -> Self {
        Self {
            tick: sample.tick,
            cells: &sample.cells,
            field_totals: &sample.field_totals,
        }
    }
}

/// Owned, canonically ordered observation sample.
///
/// Field totals are sorted by `field_id`; duplicate field identifiers are
/// summed deterministically with Q16.16 saturation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PopulationSample {
    /// Tick of the sample.
    pub tick: Tick,
    /// Living cells at the sample tick.
    pub cells: Vec<CellObservation>,
    /// Canonical field totals sorted by field identifier.
    pub field_totals: Vec<FieldTotal>,
}

impl PopulationSample {
    /// Builds a sample from a borrowed observation.
    pub fn from_observation(observation: &WorldObservation<'_>) -> Self {
        Self {
            tick: observation.tick,
            cells: observation.cells.to_vec(),
            field_totals: canonicalize_field_totals(observation.field_totals),
        }
    }

    /// Builds a sample from owned cells without field totals.
    pub fn from_cells(tick: Tick, cells: Vec<CellObservation>) -> Self {
        Self {
            tick,
            cells,
            field_totals: Vec::new(),
        }
    }

    /// Replaces field totals with their canonical representation.
    pub fn with_field_totals(mut self, totals: &[FieldTotal]) -> Self {
        self.field_totals = canonicalize_field_totals(totals);
        self
    }

    /// Borrows this sample as a [`WorldObservation`].
    pub fn observation(&self) -> WorldObservation<'_> {
        WorldObservation::from_sample(self)
    }
}

/// Sorts field totals by identifier and merges duplicates by summing raw
/// Q16.16 values with saturation.
pub fn canonicalize_field_totals(totals: &[FieldTotal]) -> Vec<FieldTotal> {
    let mut merged: BTreeMap<u16, i128> = BTreeMap::new();
    for entry in totals {
        *merged.entry(entry.field_id).or_insert(0) += i128::from(entry.total.to_raw());
    }
    merged
        .into_iter()
        .map(|(field_id, raw)| {
            let clamped = raw.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32;
            FieldTotal {
                field_id,
                total: Fx::from_raw(clamped),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_totals_are_canonical_sorted_and_merged() {
        let totals = [
            FieldTotal {
                field_id: 3,
                total: Fx::from_int(2),
            },
            FieldTotal {
                field_id: 1,
                total: Fx::from_int(1),
            },
            FieldTotal {
                field_id: 3,
                total: Fx::from_int(4),
            },
        ];
        let canonical = canonicalize_field_totals(&totals);
        assert_eq!(canonical.len(), 2);
        assert_eq!(canonical[0].field_id, 1);
        assert_eq!(canonical[0].total, Fx::from_int(1));
        assert_eq!(canonical[1].field_id, 3);
        assert_eq!(canonical[1].total, Fx::from_int(6));
    }

    #[test]
    fn sample_roundtrips_to_observation() {
        let cell = CellObservation {
            cell_id: CellId(1),
            genome_id: GenomeId(2),
            organism_id: OrganismId(3),
            birth_depth: 4,
            energy: Fx::from_int(5),
            age: 6,
            kind: 7,
        };
        let totals = [FieldTotal {
            field_id: 9,
            total: Fx::HALF,
        }];
        let obs =
            WorldObservation::new(Tick(10), std::slice::from_ref(&cell)).with_field_totals(&totals);
        let sample = PopulationSample::from_observation(&obs);
        assert_eq!(sample.tick, Tick(10));
        assert_eq!(sample.cells, vec![cell]);
        assert_eq!(sample.field_totals, totals.to_vec());
        let borrowed = sample.observation();
        assert_eq!(borrowed.tick, obs.tick);
        assert_eq!(borrowed.cells, obs.cells);
        assert_eq!(borrowed.field_totals, obs.field_totals);
        assert_eq!(PopulationSample::from_cells(Tick(1), vec![]).cells.len(), 0);
    }
}
