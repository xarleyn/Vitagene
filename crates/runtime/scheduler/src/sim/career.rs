//! Observation only. Randomized maps are lookup-only, never a source of order.
use super::*;
use std::collections::{HashMap, VecDeque};
use vitagene_protocol::{career::*, sim::GenomeRefV1};

#[cfg_attr(feature = "virtual-cluster", derive(Clone))]
pub(crate) struct CareerLedger {
    live: HashMap<CellId, CellCareerSummary>,
    dead: VecDeque<CellCareerSummary>,
    capacity: u32,
    evicted: u64,
    legacy_v11_accounting: bool,
}
impl Default for CareerLedger {
    fn default() -> Self {
        Self {
            live: HashMap::new(),
            dead: VecDeque::new(),
            capacity: DEFAULT_ARCHIVE,
            evicted: 0,
            legacy_v11_accounting: false,
        }
    }
}
pub(super) fn credit(target: &mut u64, value: impl Into<i64>) {
    *target = target.saturating_add(value.into().max(0) as u64);
}
impl CareerLedger {
    pub(super) fn phenotype_maintenance(&mut self, id: CellId, wall: i64, total: i64) {
        // Only the historical v11 export omitted pigments from the summary.
        let recorded = if self.legacy_v11_accounting {
            wall
        } else {
            total
        };
        if recorded > 0 {
            self.record(id, |c| credit(&mut c.envelope_raw, recorded));
        }
    }

    pub(super) fn intent(&mut self, id: CellId, intent: &ActionIntent) {
        self.intents(id, std::slice::from_ref(intent));
    }

    pub(super) fn intents(&mut self, id: CellId, intents: &[ActionIntent]) {
        if intents.is_empty() {
            return;
        }
        self.record(id, |c| {
            for intent in intents {
                credit(&mut c.actions, 1);
                match intent {
                    ActionIntent::Absorb { .. } => credit(&mut c.absorb_attempts, 1),
                    ActionIntent::Digest { .. } | ActionIntent::Puncture { .. } => {
                        credit(&mut c.attack_attempts, 1)
                    }
                    ActionIntent::Repair { .. } => credit(&mut c.repair_attempts, 1),
                    ActionIntent::Transfer { .. } => credit(&mut c.transfer_attempts, 1),
                    _ => {}
                }
            }
        });
    }
    pub(super) fn record(&mut self, id: CellId, update: impl FnOnce(&mut CareerCounters)) {
        if let Some(row) = self.live.get_mut(&id) {
            update(&mut row.counts)
        }
    }
    pub(super) fn age(&mut self, id: CellId, age: u64, maintenance: i64) {
        if let Some(row) = self.live.get_mut(&id) {
            row.age_ticks = age;
            credit(&mut row.counts.maintenance_raw, maintenance);
        }
    }
    fn trim(&mut self) {
        while self.dead.len() > self.capacity as usize {
            self.dead.pop_front();
            self.evicted = self.evicted.saturating_add(1);
        }
    }
    pub(super) fn seal(
        &mut self,
        id: CellId,
        tick: Tick,
        cause: DeathCause,
        matter: i64,
        energy: i64,
    ) {
        let Some(mut r) = self.live.remove(&id) else {
            return;
        };
        let code = match cause {
            DeathCause::MaintenanceUnpaid => 1,
            DeathCause::MembraneRuptured => 2,
            DeathCause::DamageLimitExceeded => 3,
            DeathCause::BiomassCollapsed => 4,
            DeathCause::Environmental => 5,
            DeathCause::ToxinDamage => 6,
            DeathCause::UserCommand => 7,
        };
        r.death = Some((tick.get(), code));
        credit(&mut r.counts.lost_raw, matter);
        credit(&mut r.counts.energy_lost_raw, energy);
        self.dead.push_back(r);
        self.trim();
    }
}
impl Simulation {
    /// Reproduces historical v11 observation bytes for explicit legacy exports.
    /// Call before processing ticks (also after restoring a checkpoint).
    /// Only future career observations change. Energy, counters, RNG, world
    /// state and the default accounting of a new run are unaffected.
    pub fn use_legacy_v11_career_accounting(&mut self) {
        self.careers.legacy_v11_accounting = true;
    }

    /// Sets the bounded dead-record archive capacity (0..=`MAX_ARCHIVE`).
    ///
    /// Lowering the capacity evicts the oldest archived records immediately and
    /// increments [`Simulation::careers_evicted`]. Observation-only: this has
    /// no effect on simulation state, `state_hash`, or RNG streams.
    pub fn set_career_retention(&mut self, capacity: u32) -> Result<(), SimError> {
        if capacity > MAX_ARCHIVE {
            return Err(SimError::Invariant("career retention above limit"));
        }
        self.careers.capacity = capacity;
        self.careers.trim();
        Ok(())
    }
    /// Current dead-record archive capacity.
    pub fn career_retention(&self) -> u32 {
        self.careers.capacity
    }
    pub fn career(&self, id: CellId) -> Option<&CellCareerSummary> {
        self.careers.live.get(&id).or_else(|| {
            self.careers
                .dead
                .iter()
                .rev()
                .find(|r| r.cell_id == id.raw())
        })
    }
    pub fn careers(&self) -> impl Iterator<Item = &CellCareerSummary> {
        self.cells
            .ids()
            .filter_map(|id| self.careers.live.get(&id))
            .chain(self.careers.dead.iter())
    }
    pub fn careers_evicted(&self) -> u64 {
        self.careers.evicted
    }
    pub fn career_snapshot(&self) -> CareerSnapshotV1 {
        let mut live: Vec<_> = self.careers.live.values().cloned().collect();
        live.sort_unstable_by_key(|r| r.cell_id);
        CareerSnapshotV1 {
            live,
            capacity: self.careers.capacity,
            evicted: self.careers.evicted,
            archived: self.careers.dead.iter().cloned().collect(),
        }
    }
    pub(crate) fn observe_birth(&mut self, id: CellId, parent: Option<CellId>) {
        let Some(cell) = self.cells.get(id) else {
            return;
        };
        let ancestor = parent.and_then(|p| self.careers.live.get(&p));
        let lineage_id = ancestor
            .map(|r| r.lineage_id)
            .or_else(|| self.lineage.record(cell.genome).map(|r| r.lineage_id.raw()))
            .unwrap_or(FOUNDER_LINEAGE_ID.raw());
        let genome = ancestor
            .filter(|_| {
                parent
                    .and_then(|p| self.cells.get(p))
                    .is_some_and(|p| p.genome == cell.genome)
            })
            .map(|r| r.genome.clone())
            .or_else(|| crate::intervention::genome_ref_for_id(self, cell.genome))
            .expect("interned birth genome");
        self.careers.live.insert(
            id,
            CellCareerSummary {
                cell_id: id.raw(),
                genome,
                lineage_id,
                parent: parent.map(|p| p.raw()),
                birth_depth: cell.birth_depth,
                birth_tick: cell.birth_tick.get(),
                observed_from: self.tick.get(),
                age_ticks: cell.age_ticks,
                death: None,
                counts: CareerCounters::default(),
            },
        );
    }
    pub(crate) fn observe_genome(&mut self, id: CellId, genome: GenomeId) {
        if let Some(reference) = crate::intervention::genome_ref_for_id(self, genome)
            && let Some(row) = self.careers.live.get_mut(&id)
        {
            row.genome = reference;
        }
    }
    pub(crate) fn restore_careers(
        &mut self,
        saved: Option<&CareerSnapshotV1>,
    ) -> Result<(), SimError> {
        self.careers.live.clear();
        self.careers.dead.clear();
        let Some(s) = saved else {
            for id in self.cells.ids().collect::<Vec<_>>() {
                self.observe_birth(id, None);
            }
            self.careers.evicted = self.counters.deaths;
            return Ok(());
        };
        s.validate(self.tick.get())
            .map_err(|_| SimError::Invariant("invalid career records"))?;
        if s.live.len() != self.cells.len() {
            return Err(SimError::Invariant("career population mismatch"));
        }
        let mut refs = HashMap::<GenomeId, GenomeRefV1>::new();
        for row in &s.live {
            let id = CellId(row.cell_id);
            let c = self.cells.get(id).ok_or(SimError::MissingCell(id))?;
            let g = refs.entry(c.genome).or_insert_with(|| {
                crate::intervention::genome_ref_for_id(self, c.genome).expect("validated genome")
            });
            if row.birth_tick != c.birth_tick.get()
                || row.age_ticks != c.age_ticks
                || row.birth_depth != c.birth_depth
            {
                return Err(SimError::Invariant("career identity mismatch"));
            }
            // The cells section is authoritative for the current genome; the
            // career record only observes the last genome it saw. A genome
            // replacement that bypassed observation hooks (for example a
            // test-only cell edit) is reconciled here instead of rejecting an
            // otherwise valid checkpoint.
            let mut restored = row.clone();
            restored.genome = g.clone();
            self.careers.live.insert(id, restored);
        }
        self.careers.dead = s.archived.iter().cloned().collect();
        self.careers.evicted = s.evicted;
        self.careers.capacity = s.capacity;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";

    #[test]
    fn genome_replacement_updates_record_without_new_birth() {
        let mut sim = Simulation::from_asm(
            crate::SimConfig {
                initial_cells: 1,
                max_cells: 8,
                ..crate::SimConfig::default()
            },
            IDLE_ASM,
        )
        .unwrap();
        let id = sim.cells.ids().next().expect("founder");
        let before = sim.career(id).expect("birth record").clone();
        let births_before = sim.counters.births;
        let new_genome = vitagene_genome::assemble("GENE Alt\n    HALT\nEND\n").unwrap();
        let new_id = sim.genomes.intern_genome(&new_genome).unwrap();
        sim.cells.get_mut(id).unwrap().genome = new_id;
        sim.observe_genome(id, new_id);

        let after = sim.career(id).expect("updated record");
        let expected_ref = crate::intervention::genome_ref_for_id(&sim, new_id).unwrap();
        assert_eq!(after.cell_id, before.cell_id);
        assert_eq!(after.genome, expected_ref);
        assert_eq!(after.lineage_id, before.lineage_id);
        assert_eq!(after.parent, before.parent);
        assert_eq!(after.birth_depth, before.birth_depth);
        assert_eq!(after.birth_tick, before.birth_tick);
        assert_eq!(after.observed_from, before.observed_from);
        assert_eq!(after.age_ticks, before.age_ticks);
        assert_eq!(after.death, before.death);
        assert_eq!(after.counts, before.counts);
        assert_eq!(sim.counters.births, births_before);
        assert_eq!(sim.career_snapshot().live.len(), 1);

        let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
        let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        assert_eq!(restored.career_snapshot(), sim.career_snapshot());
        assert_eq!(
            restored.career(id).unwrap().genome,
            expected_ref,
            "restored career keeps the replaced genome without a new birth"
        );
        assert_eq!(restored.state_hash(), sim.state_hash());
    }
}
