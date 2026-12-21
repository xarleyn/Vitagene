//! Fixed-size observation records. No simulation dependency or selection policy.
//!
//! Career records are append-only observations derived from authoritative
//! simulation state. They never feed back into simulation rules, RNG streams,
//! `state_hash`, or selection, and are persisted only as an additive,
//! versioned snapshot extension.
use crate::{Decoder, Encoder, ProtocolError, sim::GenomeRefV1};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Version tag of the career snapshot extension payload.
pub const CAREER_VERSION: u16 = 1;
/// Default bounded number of archived (dead) career records kept by a ledger.
pub const DEFAULT_ARCHIVE: u32 = 4096;
/// Largest archive capacity a snapshot may request.
pub const MAX_ARCHIVE: u32 = 65_536;

macro_rules! counters {
    ($($field:ident),+ $(,)?) => {
        /// Per-cell lifetime counters in raw simulation units (or event counts
        /// for count-like fields). All increments saturate; they are
        /// observational only and never affect simulation behavior.
        #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct CareerCounters { $(pub $field: u64,)+ }
        impl CareerCounters {
            /// Adds another record's counters component-wise with saturation.
            pub fn merge(&mut self, other: &Self) {
                $(self.$field = self.$field.saturating_add(other.$field);)+
            }
            /// Iterates counter fields in canonical declaration order.
            pub fn fields(&self) -> impl Iterator<Item = (&'static str, u64)> {
                [$( (stringify!($field), self.$field), )+].into_iter()
            }
            pub(crate) fn encode_into(&self, e: &mut Encoder) {
                $(e.write_u64(self.$field);)+
            }
            pub(crate) fn decode_from(d: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
                Ok(Self { $($field: d.read_u64()?,)+ })
            }
        }
    };
}
counters!(
    offspring,
    mutations,
    hgt_exchanges,
    hgt_integrations,
    external_raw,
    chemical_raw,
    useful_raw,
    prey_energy_raw,
    energy_lost_raw,
    vm_raw,
    maintenance_raw,
    movement_raw,
    actions_raw,
    bonds_raw,
    repair_raw,
    reinforce_raw,
    division_raw,
    envelope_raw,
    metabolism_raw,
    absorbed_raw,
    converted_raw,
    built_raw,
    transferred_raw,
    received_raw,
    lost_raw,
    actions,
    reactions,
    absorb_attempts,
    absorptions,
    attack_attempts,
    attacks,
    repair_attempts,
    repairs,
    transfer_attempts,
    transfers,
    signals,
    bonds,
    damage_dealt_raw,
    damage_taken_raw,
    healed_raw,
    mitigated_raw,
);
impl CareerCounters {
    /// Total energy spent by the cell on activity, growth and maintenance.
    ///
    /// Every category partitions actual energy debits: VM fuel, basal
    /// maintenance, movement/rotation/thrust, action costs, bonds/upkeep,
    /// repair (including wall repair), reinforcement, division/replication,
    /// envelope build/maintenance, and metabolic energy costs.
    pub fn spent_raw(&self) -> u64 {
        [
            self.vm_raw,
            self.maintenance_raw,
            self.movement_raw,
            self.actions_raw,
            self.bonds_raw,
            self.repair_raw,
            self.reinforce_raw,
            self.division_raw,
            self.envelope_raw,
            self.metabolism_raw,
        ]
        .into_iter()
        .fold(0, u64::saturating_add)
    }
}
/// One observed cell life record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellCareerSummary {
    pub cell_id: u64,
    /// Last observed genome reference; genome replacement updates this in
    /// place without creating a new birth.
    pub genome: GenomeRefV1,
    pub lineage_id: u64,
    pub parent: Option<u64>,
    pub birth_depth: u32,
    pub birth_tick: u64,
    /// First tick observed by this ledger (greater than `birth_tick` for
    /// records created by restoring a pre-career snapshot).
    pub observed_from: u64,
    pub age_ticks: u64,
    /// `(tick, permanent death code)`. `None` means right-censored (alive at
    /// the observation boundary).
    pub death: Option<(u64, u8)>,
    pub counts: CareerCounters,
}
fn invalid() -> ProtocolError {
    ProtocolError::InvalidPayload("invalid career record".into())
}
impl CellCareerSummary {
    /// True when the cell was still alive at the observation boundary.
    pub fn censored(&self) -> bool {
        self.death.is_none()
    }
    /// True when observation started after birth (missed early history).
    pub fn partial(&self) -> bool {
        self.observed_from > self.birth_tick
    }
    /// Validates tick ordering, parent ordering, age bounds and death code.
    pub fn validate(&self, tick: u64) -> Result<(), ProtocolError> {
        let end = self.death.map_or(tick, |x| x.0);
        if self.birth_tick > self.observed_from
            || self.observed_from > end
            || end > tick
            || self.death.is_some_and(|(_, c)| !(1..=7).contains(&c))
            || self.parent.is_some_and(|p| p >= self.cell_id)
            || self.age_ticks > end - self.birth_tick
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, e: &mut Encoder) {
        e.write_u64(self.cell_id);
        self.genome.encode_into(e);
        e.write_u64(self.lineage_id);
        e.write_bool(self.parent.is_some());
        if let Some(p) = self.parent {
            e.write_u64(p)
        }
        e.write_u32(self.birth_depth);
        e.write_u64(self.birth_tick);
        e.write_u64(self.observed_from);
        e.write_u64(self.age_ticks);
        e.write_bool(self.death.is_some());
        if let Some((t, c)) = self.death {
            e.write_u64(t);
            e.write_u8(c)
        }
        self.counts.encode_into(e);
    }
    pub(crate) fn decode_from(d: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let r = Self {
            cell_id: d.read_u64()?,
            genome: GenomeRefV1::decode_from(d)?,
            lineage_id: d.read_u64()?,
            parent: if d.read_bool()? {
                Some(d.read_u64()?)
            } else {
                None
            },
            birth_depth: d.read_u32()?,
            birth_tick: d.read_u64()?,
            observed_from: d.read_u64()?,
            age_ticks: d.read_u64()?,
            death: if d.read_bool()? {
                Some((d.read_u64()?, d.read_u8()?))
            } else {
                None
            },
            counts: CareerCounters::decode_from(d)?,
        };
        r.validate(u64::MAX)?;
        Ok(r)
    }
}

/// Additive, versioned career ledger extension payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CareerSnapshotV1 {
    /// Maximum archived death records retained (bounded retention policy).
    pub capacity: u32,
    /// Number of archived records evicted since observation began.
    pub evicted: u64,
    /// Living cells, strictly sorted by ascending `cell_id`.
    pub live: Vec<CellCareerSummary>,
    /// Dead cells ordered by nondecreasing death tick (retention queue order).
    pub archived: Vec<CellCareerSummary>,
}
impl CareerSnapshotV1 {
    /// Validates retention limits, canonical ordering, censoring, uniqueness
    /// and tick bounds at the snapshot's observation tick.
    pub fn validate(&self, tick: u64) -> Result<(), ProtocolError> {
        if self.capacity > MAX_ARCHIVE
            || self.archived.len() > self.capacity as usize
            || self.live.len() > crate::snapshot_v2::V2_MAX_CELLS
            || self.live.windows(2).any(|p| p[0].cell_id >= p[1].cell_id)
            || self
                .archived
                .windows(2)
                .any(|p| p[0].death.map(|d| d.0) > p[1].death.map(|d| d.0))
        {
            return Err(invalid());
        }
        let mut ids = BTreeSet::new();
        for r in &self.live {
            r.validate(tick)?;
            if !r.censored() {
                return Err(invalid());
            }
        }
        for r in &self.archived {
            r.validate(tick)?;
            if r.censored()
                || !ids.insert(r.cell_id)
                || self
                    .live
                    .binary_search_by_key(&r.cell_id, |a| a.cell_id)
                    .is_ok()
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, e: &mut Encoder) -> Result<(), ProtocolError> {
        e.write_u16(CAREER_VERSION);
        e.write_u32(self.capacity);
        e.write_u64(self.evicted);
        e.write_count_u32(self.live.len(), crate::snapshot_v2::V2_MAX_CELLS, "careers")?;
        for r in &self.live {
            r.encode_into(e)
        }
        e.write_count_u32(self.archived.len(), self.capacity as usize, "careers")?;
        for r in &self.archived {
            r.encode_into(e)
        }
        Ok(())
    }
    pub(crate) fn decode_from(d: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        if d.read_u16()? != CAREER_VERSION {
            return Err(invalid());
        }
        let capacity = d.read_u32()?;
        if capacity > MAX_ARCHIVE {
            return Err(invalid());
        }
        let evicted = d.read_u64()?;
        let mut read = |limit| {
            let n = d.read_count_u32(limit, "careers")?;
            let mut rows = Vec::new();
            for _ in 0..n {
                rows.push(CellCareerSummary::decode_from(d)?)
            }
            Ok::<_, ProtocolError>(rows)
        };
        let value = Self {
            capacity,
            evicted,
            live: read(crate::snapshot_v2::V2_MAX_CELLS)?,
            archived: read(capacity as usize)?,
        };
        // Structural invariants independent of the outer snapshot tick;
        // SchedulerStateV2 validation enforces the tick upper bound.
        value.validate(u64::MAX)?;
        Ok(value)
    }
}
