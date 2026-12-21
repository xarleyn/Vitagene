//! Public ledger checks against the cell's actual death return.

use vitagene_cell::{CellConfig, CellStore, DeathCause, PhenotypeMechanicsConfig, Q16_ONE_RAW};
use vitagene_core::{CellId, GenomeId, Tick, Vec2};
use vitagene_metabolism::{
    AuditReport, EnergyLedger, MatterLedger, ResourceKind, TestEnvironment, q_to_raw,
};

fn founder() -> (CellStore, CellId) {
    let mut store = CellStore::new();
    let id = store
        .spawn(GenomeId(1), Vec2::ZERO, Tick::ZERO, &CellConfig::default())
        .unwrap();
    (store, id)
}

fn audit_death(
    mut store: CellStore,
    id: CellId,
    before: &MatterLedger,
    phenotype: &PhenotypeMechanicsConfig,
) -> AuditReport {
    let mut initial = EnergyLedger::new();
    initial.free_energy_raw = store.total_energy_raw();
    initial.sync_matter(before);
    let outcome = store
        .kill_cell_with_config(id, DeathCause::Environmental, phenotype)
        .unwrap();
    let env = TestEnvironment::new()
        .with_local_raw(ResourceKind::Nutrients, outcome.to_field_nutrients_q)
        .with_local_raw(ResourceKind::Toxin, outcome.to_field_toxin_q)
        .with_local_raw(ResourceKind::Detritus, outcome.to_detritus_q);
    let after = MatterLedger::from_world(&store, &env);
    let mut final_energy = EnergyLedger::new();
    final_energy.sync_matter(&after);
    final_energy.record_heat(outcome.heat_raw);
    AuditReport::between(before, &after, &initial, &final_energy)
}

#[test]
fn fractional_biomass_and_membrane_keep_their_combined_potential() {
    let (mut store, id) = founder();
    let cell = store.get_mut(id).unwrap();
    cell.energy_raw = 0;
    // Each remainder contributes 144/256 raw. Together they carry one raw.
    cell.b_raw += 3;
    cell.m_raw += 3;
    let before = MatterLedger::from_world(&store, &TestEnvironment::new());
    let audit = audit_death(store, id, &before, &PhenotypeMechanicsConfig::default());
    assert_eq!(audit.energy.heat_raw, 0);
    assert_eq!(audit.energy.imbalance_raw, 0);
    assert!(audit.is_balanced());
}

#[test]
fn built_wall_is_counted_once_before_it_becomes_detritus() {
    let (mut store, id) = founder();
    let cell = store.get_mut(id).unwrap();
    cell.envelope_q16 = Q16_ONE_RAW / 2;
    cell.envelope_integrity_q16 = Q16_ONE_RAW / 4;
    let before = MatterLedger::from_world(&store, &TestEnvironment::new());
    let audit = audit_death(store, id, &before, &PhenotypeMechanicsConfig::default());
    assert_eq!(audit.total_matter_imbalance_raw, 0);
    assert!(audit.is_balanced());
}

#[test]
fn custom_wall_mass_uses_the_same_configuration_as_the_death_return() {
    let phenotype = PhenotypeMechanicsConfig {
        envelope_full_mass_q_raw: q_to_raw(6) + 1,
        ..PhenotypeMechanicsConfig::default()
    };
    let (mut store, id) = founder();
    let cell = store.get_mut(id).unwrap();
    cell.envelope_q16 = Q16_ONE_RAW / 2;
    let expected_membrane = i64::from(cell.m_raw) + q_to_raw(3);
    let before = MatterLedger::from_world_with_config(&store, &TestEnvironment::new(), &phenotype);
    assert_eq!(before.total_for(ResourceKind::Membrane), expected_membrane);
    assert!(audit_death(store, id, &before, &phenotype).is_balanced());
}
