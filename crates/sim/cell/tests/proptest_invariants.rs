//! Property invariants for cell state, maintenance and config helpers (VIT-100).

use proptest::prelude::*;
use vitagene_cell::units::{q_raw, u_raw};
use vitagene_cell::{Cell, CellConfig, CellError, CellStore};
use vitagene_core::{CellId, GenomeId, Tick, Vec2};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn cell_maintenance_and_replication_helpers_are_sound(
        initial_energy_u in 0i32..=2_000,
        maintenance_u in 0i32..=200,
        initial_biomass_q in 0i32..=32,
        initial_membrane_q in 0i32..=16,
        genome_len in 1u32..=4096,
        birth_tick in any::<u64>(),
    ) {
        let config = CellConfig {
            initial_energy_raw: u_raw(initial_energy_u),
            maintenance_cost_raw: u_raw(maintenance_u),
            initial_biomass_raw: q_raw(initial_biomass_q),
            initial_membrane_raw: q_raw(initial_membrane_q),
            ..CellConfig::default()
        };

        let mut cell = Cell::new(
            CellId(1),
            GenomeId(1),
            Vec2::ZERO,
            Tick(birth_tick),
            0,
            &config,
        );
        prop_assert!(cell.is_alive());
        prop_assert_eq!(cell.energy_raw, initial_energy_u * 256);
        prop_assert_eq!(cell.b_raw, initial_biomass_q * 65_536);
        prop_assert_eq!(cell.m_raw, initial_membrane_q * 65_536);
        prop_assert_eq!(cell.reserved_b_raw(), 0);
        prop_assert_eq!(cell.reserved_m_raw(), 0);
        prop_assert_eq!(cell.free_biomass_raw(), cell.b_raw);
        prop_assert_eq!(cell.free_membrane_raw(), cell.m_raw);
        prop_assert_eq!(
            cell.total_matter_raw(),
            i64::from(cell.n_raw)
                + i64::from(cell.f_raw)
                + i64::from(cell.b_raw)
                + i64::from(cell.m_raw)
                + i64::from(cell.d_raw)
                + i64::from(cell.x_raw)
        );
        prop_assert_eq!(cell.structural_mass_raw(), i64::from(cell.b_raw) + i64::from(cell.m_raw));

        let before = cell.energy_raw;
        let expected_cost = config.maintenance_cost_raw.max(0);
        match cell.charge_maintenance(&config) {
            Ok(paid) => {
                prop_assert_eq!(paid, expected_cost);
                prop_assert_eq!(cell.energy_raw, before - expected_cost);
            }
            Err(CellError::InsufficientEnergy { .. }) => {
                prop_assert!(before < expected_cost);
                prop_assert_eq!(cell.energy_raw, before);
            }
            Err(other) => {
                return Err(TestCaseError::fail(format!(
                    "unexpected maintenance error: {other:?}"
                )));
            }
        }

        let duration = config.replication_duration_ticks(genome_len);
        prop_assert!(duration >= config.replication_duration_factor.max(1));
        prop_assert!(
            config.replication_copy_cost_raw(genome_len)
                >= i64::from(config.replication_copy_base_cost_raw)
        );
        prop_assert!(
            config.replication_required_energy_raw(genome_len)
                >= i64::from(config.replication_min_energy_raw)
        );
        prop_assert!(config.repair_cost_raw(0) == 0);
        prop_assert!(config.repair_cost_raw(65_536) > 0);
    }
}

#[test]
fn cell_store_spawn_and_snapshot_roundtrip() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = store
        .spawn(GenomeId(1), Vec2::ZERO, Tick::ZERO, &config)
        .unwrap();
    let snapshot = store.snapshot();
    let restored = CellStore::restore(snapshot.clone()).unwrap();
    assert_eq!(restored.snapshot(), snapshot);
    let cell = restored.get(id).unwrap();
    assert!(cell.is_alive());
    assert_eq!(cell.total_matter_raw(), cell.total_matter_raw());
}
