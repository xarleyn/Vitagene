//! Property invariants for metabolism units, ledgers and light accumulation
//! (VIT-100).

use proptest::prelude::*;
use vitagene_cell::units::{Q_RAW, U_RAW, potential_raw, q_to_raw, raw_to_u_floor, u_to_raw};
use vitagene_cell::{Cell, CellConfig};
use vitagene_core::{CellId, GenomeId, Tick, Vec2};
use vitagene_metabolism::{
    EnergyLedger, MatterLedger, PotentialLedger, ResourceKind, TestEnvironment, accumulate_light,
};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn unit_conversions_and_potentials_are_exact(
        u in -1_000_000i64..=1_000_000,
        q in -10_000i64..=10_000,
        offset in -1_000i64..=1_000,
    ) {
        prop_assert_eq!(u_to_raw(u), u.saturating_mul(U_RAW));
        prop_assert_eq!(raw_to_u_floor(u_to_raw(u)), u);
        prop_assert_eq!(q_to_raw(q), q.saturating_mul(Q_RAW));
        let raw = u_to_raw(u).saturating_add(offset);
        prop_assert_eq!(raw_to_u_floor(raw), raw / U_RAW);
        prop_assert_eq!(potential_raw(q_to_raw(q), 64), q * 64 * U_RAW);
        prop_assert_eq!(potential_raw(q_to_raw(q), 0), 0);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn matter_and_energy_ledgers_are_conservative(
        deltas in prop::collection::vec(-100_000i64..=100_000, 0..=12),
        bucket_shift in any::<u8>(),
    ) {
        let mut ledger = MatterLedger::new();
        for (index, delta) in deltas.iter().enumerate() {
            let resource = ResourceKind::ALL[index % ResourceKind::COUNT];
            match (bucket_shift.wrapping_add(index as u8)) % 5 {
                0 => ledger.add_fields_raw(resource, *delta),
                1 => ledger.add_cells_raw(resource, *delta),
                2 => ledger.add_detritus_raw(resource, *delta),
                3 => ledger.add_transport_raw(resource, *delta),
                _ => ledger.add_pending_raw(resource, *delta),
            }
        }
        let totals = ledger.channel_totals();
        for (index, resource) in ResourceKind::ALL.iter().enumerate() {
            prop_assert_eq!(totals[index], ledger.total_for(*resource));
        }
        prop_assert_eq!(
            totals.iter().copied().sum::<i64>(),
            ledger.total_matter_raw()
        );
        let potential = PotentialLedger::from_matter_ledger(&ledger);
        for resource in ResourceKind::ALL {
            prop_assert_eq!(potential.matter_raw_for(resource), ledger.total_for(resource));
        }

        let mut energy = EnergyLedger::new();
        energy.sync_matter(&ledger);
        energy.free_energy_raw = 10_000;
        energy.record_external_input(500);
        energy.record_heat(200);
        energy.record_export(50);
        let initial_pool =
            energy.pool_total_raw() + energy.heat_raw + energy.export_raw - energy.external_input_raw;
        prop_assert_eq!(energy.conservation_residual_raw(initial_pool), 0);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn light_accumulator_is_monotone_and_clamped(
        start in any::<i32>(),
        light in any::<i32>(),
    ) {
        let config = CellConfig::default();
        let mut cell = Cell::new(
            CellId(1),
            GenomeId(1),
            Vec2::ZERO,
            Tick::ZERO,
            0,
            &config,
        );
        cell.light_accumulator_raw = start;
        let env = TestEnvironment::default().with_light_raw(light);
        let before_clamped = start.clamp(0, 65_536);
        let light_clamped = light.clamp(0, 65_536);
        let expected = before_clamped.saturating_add(light_clamped).min(65_536);
        let after = accumulate_light(&mut cell, &env);
        prop_assert_eq!(after, expected);
        prop_assert_eq!(cell.light_accumulator_raw, expected);
        prop_assert!((0..=65_536).contains(&after));
        prop_assert!(after >= before_clamped);
    }
}
