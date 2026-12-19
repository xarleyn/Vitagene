//! Deterministic metabolism, economy example, and ledger tests.

use vitagene_cell::{Cell, CellConfig, CellStore, DeathCause};
use vitagene_core::{CellId, GenomeId, Tick, Vec2};
use vitagene_genevm::ActionIntent;

use crate::{
    AuditReport, CatalogError, EnergyLedger, FlowSite, MatterLedger, MetabolicEffect,
    MetabolicError, MetabolismConfig, ReactionCatalog, ReactionDef, ReactionOutcome, ResourceKind,
    StoichTerm, StorageKind, TestEnvironment, accumulate_light, apply_intent, apply_intent_compact,
    default_v1_defs, execute_reaction_quantum, q_to_raw, step_metabolism, u_to_raw,
};

fn raw_u(u: i64) -> i32 {
    u_to_raw(u) as i32
}

fn raw_q(q: i64) -> i32 {
    q_to_raw(q) as i32
}

fn new_cell() -> Cell {
    Cell::new(
        CellId::new(1),
        GenomeId::new(1),
        Vec2::ZERO,
        Tick::ZERO,
        0,
        &CellConfig::default(),
    )
}

fn new_catalog() -> ReactionCatalog {
    ReactionCatalog::default_v1()
}

#[test]
fn catalog_v1_matches_table_and_validates() {
    let config = MetabolismConfig::default();
    let catalog = new_catalog();
    catalog.validate(&config).unwrap();
    assert_eq!(catalog.reactions().len(), 9);
    assert_eq!(catalog.execution_order(), &[0, 2, 1, 3, 4, 5, 6, 8]);
    for (id, def) in catalog.iter().enumerate() {
        assert_eq!(def.id as usize, id);
        def.validate(&config).unwrap();
        assert_eq!(def.input_matter_raw(), q_to_raw(1));
        assert_eq!(def.output_matter_raw(), q_to_raw(1));
        assert_eq!(def.energy_lhs_raw(), def.energy_rhs_raw());
    }

    let expected = [
        (0u8, 96i64, 176i64, 16i64, true),
        (1, 56, 0, 8, true),
        (2, 40, 0, 8, true),
        (3, 0, 0, 16, true),
        (4, 0, 0, 16, true),
        (5, -8, 0, 40, true),
        (6, -8, 0, 40, true),
        (7, 0, 0, 48, false),
        (8, 32, 0, 16, true),
    ];
    for (id, delta_u, ext_u, heat_u, cell_exec) in expected {
        let def = catalog.get(id).unwrap();
        assert_eq!(def.energy_delta_raw, u_to_raw(delta_u));
        assert_eq!(def.external_energy_raw, u_to_raw(ext_u));
        assert_eq!(def.heat_raw, u_to_raw(heat_u));
        assert_eq!(def.cell_executable, cell_exec);
    }

    // Potentials and channel mapping.
    assert_eq!(ResourceKind::Nutrients.potential_u_per_q(), 0);
    assert_eq!(ResourceKind::Fuel.potential_u_per_q(), 64);
    assert_eq!(ResourceKind::Fuel.potential_raw_per_q(), 16_384);
    assert_eq!(ResourceKind::Biomass.potential_raw_per_q(), 12_288);
    assert_eq!(ResourceKind::Membrane.potential_raw_per_q(), 12_288);
    assert_eq!(ResourceKind::Detritus.potential_raw_per_q(), 12_288);
    assert_eq!(ResourceKind::Toxin.potential_raw_per_q(), 8_192);
    for resource in ResourceKind::ALL {
        assert_eq!(
            ResourceKind::from_channel(resource.channel()),
            Some(resource)
        );
        assert_eq!(ResourceKind::from_index(resource.index()), Some(resource));
    }
    assert_eq!(ResourceKind::from_channel(6), None);

    // Lookups: D->N resolves to cell digestion (2), not environmental decay (7).
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Detritus, ResourceKind::Nutrients)
            .unwrap(),
        2
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Nutrients, ResourceKind::Fuel)
            .unwrap(),
        0
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Fuel, ResourceKind::Nutrients)
            .unwrap(),
        1
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Fuel, ResourceKind::Biomass)
            .unwrap(),
        3
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Fuel, ResourceKind::Membrane)
            .unwrap(),
        4
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Fuel, ResourceKind::Toxin)
            .unwrap(),
        5
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Toxin, ResourceKind::Nutrients)
            .unwrap(),
        6
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Biomass, ResourceKind::Nutrients)
            .unwrap(),
        8
    );
    assert_eq!(
        catalog
            .find_conversion(ResourceKind::Biomass, ResourceKind::Fuel)
            .unwrap_err(),
        MetabolicError::UnknownConversion {
            from: ResourceKind::Biomass,
            to: ResourceKind::Fuel,
        }
    );
    assert_eq!(catalog.find_synthesis(ResourceKind::Fuel).unwrap(), 0);
    assert_eq!(catalog.find_synthesis(ResourceKind::Biomass).unwrap(), 3);
    assert_eq!(catalog.find_synthesis(ResourceKind::Membrane).unwrap(), 4);
    assert_eq!(catalog.find_synthesis(ResourceKind::Toxin).unwrap(), 5);
    assert!(matches!(
        catalog.find_synthesis(ResourceKind::Nutrients),
        Err(MetabolicError::AmbiguousReaction { .. })
    ));
    assert_eq!(
        catalog.find_synthesis(ResourceKind::Detritus).unwrap_err(),
        MetabolicError::UnknownSynthesis {
            product: ResourceKind::Detritus,
        }
    );

    // Reject imbalanced definitions.
    let bad_mass = ReactionDef::new(
        20,
        "bad_mass",
        vec![StoichTerm::new(
            ResourceKind::Nutrients,
            q_to_raw(1),
            FlowSite::Cell,
        )],
        vec![StoichTerm::new(
            ResourceKind::Fuel,
            q_to_raw(1) - 1,
            FlowSite::Cell,
        )],
        96,
        176,
        16,
        true,
    );
    assert!(matches!(
        bad_mass.validate(&config),
        Err(crate::ReactionValidationError::MatterImbalanced { .. })
    ));
    let bad_energy = ReactionDef::new(
        21,
        "bad_energy",
        vec![StoichTerm::quantum(ResourceKind::Nutrients, FlowSite::Cell)],
        vec![StoichTerm::quantum(ResourceKind::Fuel, FlowSite::Cell)],
        96,
        175,
        16,
        true,
    );
    assert!(matches!(
        bad_energy.validate(&config),
        Err(crate::ReactionValidationError::EnergyImbalanced { .. })
    ));
    let negative_heat = ReactionDef::new(
        22,
        "negative_heat",
        vec![StoichTerm::quantum(ResourceKind::Nutrients, FlowSite::Cell)],
        vec![StoichTerm::quantum(ResourceKind::Fuel, FlowSite::Cell)],
        96,
        176,
        -1,
        true,
    );
    assert!(matches!(
        negative_heat.validate(&config),
        Err(crate::ReactionValidationError::NegativeHeat { .. })
    ));
    let two_q = ReactionDef::new(
        23,
        "two_q",
        vec![StoichTerm::new(
            ResourceKind::Nutrients,
            q_to_raw(2),
            FlowSite::Cell,
        )],
        vec![StoichTerm::new(
            ResourceKind::Fuel,
            q_to_raw(2),
            FlowSite::Cell,
        )],
        192,
        352,
        32,
        true,
    );
    assert!(matches!(
        two_q.validate(&config),
        Err(crate::ReactionValidationError::MatterNotOneQuantum { .. })
    ));
    let tiny_capacity = MetabolismConfig {
        max_biomass_raw: q_to_raw(1) - 1,
        ..MetabolismConfig::default()
    };
    assert!(matches!(
        catalog
            .get(crate::REACTION_BIOMASS_SYNTHESIS)
            .unwrap()
            .validate(&tiny_capacity),
        Err(crate::ReactionValidationError::CapacityTooSmall { .. })
    ));
    let zero_capacity = MetabolismConfig {
        max_toxin_raw: 0,
        ..MetabolismConfig::default()
    };
    assert!(matches!(
        catalog
            .get(crate::REACTION_TOXIN_SYNTHESIS)
            .unwrap()
            .validate(&zero_capacity),
        Err(crate::ReactionValidationError::NonPositiveCapacity { .. })
    ));

    // Catalog-level validation of duplicates and execution order.
    let mut dup = default_v1_defs();
    dup.push(dup[0].clone());
    assert_eq!(
        ReactionCatalog::from_defs(dup, vec![0, 2, 1, 3, 4, 5, 6, 8], &config),
        Err(CatalogError::DuplicateReactionId(0))
    );
    let defs = default_v1_defs();
    assert_eq!(
        ReactionCatalog::from_defs(defs.clone(), vec![0, 2, 1], &config),
        Err(CatalogError::MissingFromOrder(3))
    );
    let with_env = vec![0, 2, 1, 3, 4, 5, 6, 7, 8];
    assert_eq!(
        ReactionCatalog::from_defs(defs.clone(), with_env, &config),
        Err(CatalogError::NonCellReactionInOrder(7))
    );
    assert_eq!(
        ReactionCatalog::from_defs(defs.clone(), vec![0, 0, 2, 1, 3, 4, 5, 6, 8], &config),
        Err(CatalogError::DuplicateOrderReaction(0))
    );
    assert_eq!(
        ReactionCatalog::from_defs(defs, vec![0, 2, 1, 3, 4, 5, 6, 8, 99], &config),
        Err(CatalogError::UnknownOrderReaction(99))
    );
}

#[test]
fn light_accumulator_fractions_and_overflow_loss() {
    let catalog = new_catalog();
    let config = MetabolismConfig::default();
    let cell_config = CellConfig::default();
    let q1 = q_to_raw(1) as i32;

    for (numerator, denominator, expected_executions, expected_trace) in [
        (1i64, 4i64, 1usize, vec![16_384, 32_768, 49_152, 0]),
        (1, 2, 2, vec![32_768, 0, 32_768, 0]),
        // 0.75 loses 0.5 at tick 2 because the accumulator caps at 1.0.
        (3, 4, 2, vec![49_152, 0, 49_152, 0]),
        (1, 1, 4, vec![0, 0, 0, 0]),
    ] {
        let light_raw = ((65_536i64 * numerator) / denominator) as i32;
        let mut cell = Cell::new(
            CellId::new(1),
            GenomeId::new(1),
            Vec2::ZERO,
            Tick::ZERO,
            0,
            &cell_config,
        );
        let mut env = TestEnvironment::new()
            .with_light_raw(light_raw)
            .with_local_q(ResourceKind::Nutrients, 100);
        let mut trace = Vec::new();
        let mut executed = 0usize;
        for _ in 0..4 {
            let report = step_metabolism(&mut cell, &[0], &mut env, &catalog, &config).unwrap();
            trace.push(report.light_after_raw);
            executed += report
                .outcomes
                .iter()
                .filter(|outcome| {
                    matches!(
                        outcome,
                        ReactionOutcome::Executed(effect) if effect.reaction_id == 0
                    )
                })
                .count();
        }
        assert_eq!(executed, expected_executions, "I={numerator}/{denominator}");
        assert_eq!(trace, expected_trace, "I={numerator}/{denominator}");
    }

    // No request: accumulator saturates at 1.0 and excess light is discarded.
    let mut cell = new_cell();
    let mut env = TestEnvironment::new().with_light_raw(49_152); // 0.75
    let r1 = step_metabolism(&mut cell, &[], &mut env, &catalog, &config).unwrap();
    assert_eq!(r1.light_after_raw, 49_152);
    let r2 = step_metabolism(&mut cell, &[], &mut env, &catalog, &config).unwrap();
    assert_eq!(r2.light_after_raw, 65_536);
    let r3 = step_metabolism(&mut cell, &[], &mut env, &catalog, &config).unwrap();
    assert_eq!(r3.light_after_raw, 65_536);
    env.set_light_raw(0);
    env.set_local_q(ResourceKind::Nutrients, 1);
    let r4 = step_metabolism(&mut cell, &[0], &mut env, &catalog, &config).unwrap();
    assert_eq!(r4.light_before_raw, 65_536);
    assert_eq!(r4.light_after_raw, 0);
    assert_eq!(r4.executed().count(), 1);
    assert_eq!(cell.f_raw, q1);

    // Direct accumulation helper clamps light and discards overflow.
    let mut cell = new_cell();
    let env = TestEnvironment::new().with_light_raw(100_000);
    assert_eq!(accumulate_light(&mut cell, &env), 65_536);
    assert_eq!(cell.light_accumulator_raw, 65_536);
    let env_neg = TestEnvironment::new().with_light_raw(-10);
    assert_eq!(accumulate_light(&mut cell, &env_neg), 65_536);
}

/// Simulates the 60 Hz base timeline with maintenance (1u/base tick), VM cost
/// at 30 Hz (every even base tick), and metabolism at 10 Hz (every 6th base
/// tick, i.e. ticks 6, 12, ..., 96 within 100 base ticks).
struct SimResult {
    heat_raw: i64,
    external_input_raw: i64,
    executed: [usize; 9],
    rejected_storage_full: usize,
    rejected_other: usize,
    reports: usize,
}

fn simulate_100_ticks(
    store: &mut CellStore,
    id: CellId,
    env: &mut TestEnvironment,
    requests: &[u8],
    vm_cost_u_per_vm_tick: i64,
    catalog: &ReactionCatalog,
    met_config: &MetabolismConfig,
) -> SimResult {
    let cell_config = CellConfig::default();
    let mut heat_raw = 0i64;
    let mut external_input_raw = 0i64;
    let mut executed = [0usize; 9];
    let mut rejected_storage_full = 0usize;
    let mut rejected_other = 0usize;
    let mut reports = 0usize;

    for t in 1..=100u64 {
        match store.charge_maintenance(id, &cell_config).unwrap() {
            vitagene_cell::MaintenanceOutcome::Paid { cost_raw } => {
                heat_raw += i64::from(cost_raw);
            }
            vitagene_cell::MaintenanceOutcome::Died(_) => panic!("cell starved unexpectedly"),
        }
        if t % 2 == 0 {
            let cost = u_to_raw(vm_cost_u_per_vm_tick);
            let cell = store.get_mut(id).unwrap();
            assert!((cell.energy_raw as i64) >= cost);
            cell.energy_raw -= cost as i32;
            heat_raw += cost;
        }
        if t % 6 == 0 {
            let cell = store.get_mut(id).unwrap();
            let report = step_metabolism(cell, requests, env, catalog, met_config).unwrap();
            reports += 1;
            for outcome in &report.outcomes {
                match outcome {
                    ReactionOutcome::Executed(effect) => {
                        executed[effect.reaction_id as usize] += 1;
                        heat_raw += effect.heat_raw;
                        external_input_raw += effect.external_energy_raw;
                    }
                    ReactionOutcome::Rejected(MetabolicError::StorageFull { .. }) => {
                        rejected_storage_full += 1;
                    }
                    ReactionOutcome::Rejected(_) => rejected_other += 1,
                }
            }
        }
    }
    SimResult {
        heat_raw,
        external_input_raw,
        executed,
        rejected_storage_full,
        rejected_other,
        reports,
    }
}

#[test]
fn economy_example_a_photosynthetic_cell_over_100_ticks() {
    let catalog = new_catalog();
    let met_config = MetabolismConfig::default();
    let cell_config = CellConfig::default();
    let mut store = CellStore::new();
    let id = store
        .spawn(
            GenomeId::new(1),
            Vec2::from_ints(0, 0),
            Tick::ZERO,
            &cell_config,
        )
        .unwrap();
    let mut env = TestEnvironment::new()
        .with_light_raw(65_536)
        .with_local_q(ResourceKind::Nutrients, 100);

    let matter_before = MatterLedger::from_world(&store, &env);
    let mut energy_before = EnergyLedger::new();
    energy_before.free_energy_raw = store.total_energy_raw();
    energy_before.sync_matter(&matter_before);
    assert_eq!(matter_before.total_matter_raw(), q_to_raw(112));
    assert_eq!(energy_before.pool_total_raw(), u_to_raw(512 + 12 * 48));

    // Requests per metabolic tick: photosynthesis (0), biomass (3), membrane (4).
    let sim = simulate_100_ticks(
        &mut store,
        id,
        &mut env,
        &[0, 3, 4],
        12,
        &catalog,
        &met_config,
    );
    assert_eq!(sim.reports, 16);
    assert_eq!(sim.executed[0], 16);
    assert_eq!(sim.executed[3], 8);
    assert_eq!(sim.executed[4], 4);
    // B/M capacity rejections in later ticks leave F unconsumed (F ends at 4q).
    assert_eq!(sim.rejected_storage_full, 8 + 4);
    // In the first 8 ticks reaction 4 has no F left after reaction 3 took it.
    assert_eq!(sim.rejected_other, 8);

    let cell = store.get(id).unwrap();
    assert_eq!(cell.energy_raw as i64, u_to_raw(1348));
    assert_eq!(cell.b_raw, raw_q(16));
    assert_eq!(cell.m_raw, raw_q(8));
    assert_eq!(cell.f_raw, raw_q(4));
    assert_eq!(cell.n_raw, 0);
    assert_eq!(cell.d_raw, 0);
    assert_eq!(cell.x_raw, 0);
    assert_eq!(cell.light_accumulator_raw, 0);
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q_to_raw(84));
    assert_eq!(env.local_raw(ResourceKind::Detritus), 0);

    let matter_after = MatterLedger::from_world(&store, &env);
    assert_eq!(matter_after.total_matter_raw(), q_to_raw(112));

    let mut energy_after = EnergyLedger::new();
    energy_after.free_energy_raw = store.total_energy_raw();
    energy_after.sync_matter(&matter_after);
    energy_after.record_heat(sim.heat_raw);
    energy_after.record_external_input(sim.external_input_raw);

    let audit = AuditReport::between(&matter_before, &matter_after, &energy_before, &energy_after);
    assert!(audit.is_matter_conserved());
    assert!(audit.is_energy_conserved());
    assert!(audit.is_balanced());

    assert_eq!(sim.heat_raw, u_to_raw(1148));
    assert_eq!(sim.external_input_raw, u_to_raw(2816));
    assert_eq!(audit.energy.before_pool_raw, u_to_raw(1088));
    assert_eq!(audit.energy.external_in_raw, u_to_raw(2816));
    assert_eq!(audit.energy.after_pool_raw, u_to_raw(1348 + 1408));
    assert_eq!(audit.energy.heat_raw, u_to_raw(1148));
    // 1088u + 2816u = 3904u = 2756u + 1148u.
    assert_eq!(
        audit.energy.before_pool_raw + audit.energy.external_in_raw,
        u_to_raw(3904)
    );
    assert_eq!(
        audit.energy.after_pool_raw + audit.energy.heat_raw,
        u_to_raw(3904)
    );
    assert_eq!(
        energy_before.conservation_residual_raw(audit.energy.before_pool_raw),
        0
    );
    assert_eq!(
        energy_after.conservation_residual_raw(audit.energy.before_pool_raw),
        0
    );

    // Per-channel net changes (transmutations are legitimate; sum is zero).
    assert_eq!(
        audit.channel(ResourceKind::Nutrients).imbalance_raw,
        -q_to_raw(16)
    );
    assert_eq!(audit.channel(ResourceKind::Fuel).imbalance_raw, q_to_raw(4));
    assert_eq!(
        audit.channel(ResourceKind::Biomass).imbalance_raw,
        q_to_raw(8)
    );
    assert_eq!(
        audit.channel(ResourceKind::Membrane).imbalance_raw,
        q_to_raw(4)
    );
    assert_eq!(audit.channel(ResourceKind::Detritus).imbalance_raw, 0);
    assert_eq!(audit.channel(ResourceKind::Toxin).imbalance_raw, 0);
}

#[test]
fn economy_example_b_starvation_over_100_ticks() {
    let catalog = new_catalog();
    let met_config = MetabolismConfig::default();
    let cell_config = CellConfig::default();
    let mut store = CellStore::new();
    let id = store
        .spawn(
            GenomeId::new(1),
            Vec2::from_ints(0, 0),
            Tick::ZERO,
            &cell_config,
        )
        .unwrap();
    let mut env = TestEnvironment::new();
    let matter_before = MatterLedger::from_world(&store, &env);
    let mut energy_before = EnergyLedger::new();
    energy_before.free_energy_raw = store.total_energy_raw();
    energy_before.sync_matter(&matter_before);

    // HALT-only cell: no metabolic reactions; VM cost 2u (dispatch + HALT).
    let sim = simulate_100_ticks(&mut store, id, &mut env, &[], 2, &catalog, &met_config);
    assert_eq!(sim.reports, 16);
    assert_eq!(sim.executed, [0; 9]);
    assert_eq!(sim.rejected_storage_full, 0);
    assert_eq!(sim.external_input_raw, 0);
    assert_eq!(sim.heat_raw, u_to_raw(200));

    let cell = store.get(id).unwrap();
    assert_eq!(cell.energy_raw as i64, u_to_raw(312));
    assert_eq!(cell.b_raw, raw_q(8));
    assert_eq!(cell.m_raw, raw_q(4));
    assert_eq!(cell.f_raw, 0);
    assert_eq!(cell.n_raw, 0);

    let matter_after = MatterLedger::from_world(&store, &env);
    assert_eq!(matter_after, matter_before);
    let mut energy_after = EnergyLedger::new();
    energy_after.free_energy_raw = store.total_energy_raw();
    energy_after.sync_matter(&matter_after);
    energy_after.record_heat(sim.heat_raw);
    let audit = AuditReport::between(&matter_before, &matter_after, &energy_before, &energy_after);
    assert!(audit.is_balanced());
    assert_eq!(audit.energy.before_pool_raw, u_to_raw(1088));
    assert_eq!(audit.energy.after_pool_raw, u_to_raw(312 + 576));
    assert_eq!(audit.energy.heat_raw, u_to_raw(200));
}

#[test]
fn economy_example_c_detritus_feeding_over_100_ticks() {
    let catalog = new_catalog();
    let met_config = MetabolismConfig::default();
    let cell_config = CellConfig::default();
    let mut store = CellStore::new();
    let id = store
        .spawn(
            GenomeId::new(1),
            Vec2::from_ints(0, 0),
            Tick::ZERO,
            &cell_config,
        )
        .unwrap();
    let mut env = TestEnvironment::new().with_local_q(ResourceKind::Detritus, 20);
    let matter_before = MatterLedger::from_world(&store, &env);
    let mut energy_before = EnergyLedger::new();
    energy_before.free_energy_raw = store.total_energy_raw();
    energy_before.sync_matter(&matter_before);
    assert_eq!(matter_before.total_matter_raw(), q_to_raw(32));
    assert_eq!(energy_before.pool_total_raw(), u_to_raw(2048));

    // G2-style detritivore: digestion reaction 2 each metabolic tick.
    let sim = simulate_100_ticks(&mut store, id, &mut env, &[2], 4, &catalog, &met_config);
    assert_eq!(sim.reports, 16);
    assert_eq!(sim.executed[2], 16);
    assert_eq!(sim.rejected_storage_full, 0);
    assert_eq!(sim.external_input_raw, 0);
    assert_eq!(sim.heat_raw, u_to_raw(100 + 200 + 128));

    let cell = store.get(id).unwrap();
    assert_eq!(cell.energy_raw as i64, u_to_raw(852));
    assert_eq!(cell.b_raw, raw_q(8));
    assert_eq!(cell.m_raw, raw_q(4));
    assert_eq!(cell.f_raw, 0);
    assert_eq!(cell.n_raw, 0);
    assert_eq!(cell.d_raw, 0);
    assert_eq!(env.local_raw(ResourceKind::Detritus), q_to_raw(4));
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q_to_raw(16));

    let matter_after = MatterLedger::from_world(&store, &env);
    assert_eq!(matter_after.total_matter_raw(), q_to_raw(32));
    let mut energy_after = EnergyLedger::new();
    energy_after.free_energy_raw = store.total_energy_raw();
    energy_after.sync_matter(&matter_after);
    energy_after.record_heat(sim.heat_raw);
    let audit = AuditReport::between(&matter_before, &matter_after, &energy_before, &energy_after);
    assert!(audit.is_matter_conserved());
    assert!(audit.is_energy_conserved());
    assert_eq!(audit.energy.before_pool_raw, u_to_raw(2048));
    assert_eq!(audit.energy.after_pool_raw, u_to_raw(852 + 576 + 192));
    assert_eq!(audit.energy.heat_raw, u_to_raw(428));
    assert_eq!(
        audit.energy.after_pool_raw + audit.energy.heat_raw,
        u_to_raw(2048)
    );
    // Prompt's scoped audit excluding constant structural B/M potential (576u):
    // E 852u + remaining D potential 192u = 1044u; heat 428u; total 1472u.
    let free_plus_remaining_detritus_potential = u_to_raw(852) + 4 * u_to_raw(48);
    assert_eq!(free_plus_remaining_detritus_potential, u_to_raw(1044));
    assert_eq!(sim.heat_raw, u_to_raw(428));
    assert_eq!(
        free_plus_remaining_detritus_potential + sim.heat_raw,
        u_to_raw(1472)
    );
}

#[test]
fn no_free_cycle_total_energy_never_increases_without_light() {
    let catalog = new_catalog();
    let config = MetabolismConfig::default();
    // Every non-external reaction satisfies dE + dP = -H <= 0.
    for def in catalog.iter() {
        let delta_total =
            def.energy_delta_raw + def.output_potential_raw() - def.input_potential_raw();
        assert_eq!(
            delta_total,
            def.external_energy_raw - def.heat_raw,
            "reaction {}",
            def.id
        );
        if def.external_energy_raw == 0 {
            assert!(delta_total <= 0, "reaction {}", def.id);
        }
    }

    // F -> B -> N pathway: 64u F potential becomes 32u free energy + 32u heat.
    let mut cell = new_cell();
    cell.b_raw = 0;
    cell.m_raw = 0;
    cell.f_raw = raw_q(1);
    let initial_e = cell.energy_raw as i64;
    let initial_total = initial_e + ResourceKind::Fuel.potential_raw(q_to_raw(1));
    let mut env = TestEnvironment::new();
    let mut heat = 0i64;

    let effect = execute_reaction_quantum(&mut cell, 3, &mut env, &catalog, &config).unwrap();
    heat += effect.heat_raw;
    assert_eq!(cell.energy_raw as i64, initial_e);
    assert_eq!(cell.b_raw, raw_q(1));
    assert_eq!(
        cell.energy_raw as i64 + ResourceKind::Biomass.potential_raw(q_to_raw(1)),
        initial_total - u_to_raw(16)
    );

    let effect = execute_reaction_quantum(&mut cell, 8, &mut env, &catalog, &config).unwrap();
    heat += effect.heat_raw;
    assert_eq!(cell.energy_raw as i64, initial_e + u_to_raw(32));
    assert_eq!(cell.b_raw, 0);
    assert_eq!(cell.n_raw, raw_q(1));
    assert_eq!(heat, u_to_raw(32));
    let final_total =
        cell.energy_raw as i64 + ResourceKind::Nutrients.potential_raw(cell.n_raw as i64);
    assert!(final_total <= initial_total);
    assert_eq!(final_total + heat, initial_total);

    // Direct respiration is more efficient: 64u -> 56u E + 8u heat.
    let mut direct = new_cell();
    direct.f_raw = raw_q(1);
    let e0 = direct.energy_raw as i64;
    let effect = execute_reaction_quantum(&mut direct, 1, &mut env, &catalog, &config).unwrap();
    assert_eq!(direct.energy_raw as i64, e0 + u_to_raw(56));
    assert_eq!(effect.heat_raw, u_to_raw(8));
    assert!(
        direct.energy_raw as i64 + direct.f_raw as i64
            <= e0 + ResourceKind::Fuel.potential_raw(q_to_raw(1))
    );
}

#[test]
fn reactions_are_atomic_on_storage_full_missing_reactant_and_missing_energy() {
    let catalog = new_catalog();
    let config = MetabolismConfig::default();
    let mut env = TestEnvironment::new();
    let q = q_to_raw(1);

    // StorageFull: B is already at capacity 16q, F=1q must not be consumed.
    let mut cell = new_cell();
    cell.b_raw = raw_q(16);
    cell.f_raw = raw_q(1);
    let snapshot = cell.clone();
    let err = execute_reaction_quantum(&mut cell, 3, &mut env, &catalog, &config).unwrap_err();
    assert_eq!(
        err,
        MetabolicError::StorageFull {
            storage: StorageKind::Resource(ResourceKind::Biomass),
            capacity_raw: q_to_raw(16),
            stored_raw: q_to_raw(17),
        }
    );
    assert_eq!(cell, snapshot);

    // Same via typed Convert intent and via step_metabolism.
    let err = apply_intent(
        &mut cell,
        &ActionIntent::Convert {
            from: 1,
            to: 2,
            amount: q as i32,
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap_err();
    assert!(matches!(err, MetabolicError::StorageFull { .. }));
    assert_eq!(cell, snapshot);
    let report = step_metabolism(&mut cell, &[3], &mut env, &catalog, &config).unwrap();
    assert_eq!(report.executed().count(), 0);
    assert!(matches!(
        report.rejected().next(),
        Some(MetabolicError::StorageFull { .. })
    ));
    assert_eq!(cell, snapshot);

    // MissingReactant: F=0 -> reaction 3 fails without touching energy.
    let mut cell = new_cell();
    let snapshot = cell.clone();
    let err = execute_reaction_quantum(&mut cell, 3, &mut env, &catalog, &config).unwrap_err();
    assert_eq!(
        err,
        MetabolicError::MissingReactant {
            resource: ResourceKind::Fuel,
            required_raw: q,
            available_raw: 0,
        }
    );
    assert_eq!(cell, snapshot);

    // MissingEnergy: toxin synthesis costs 8u; cell has only 4u.
    let mut cell = new_cell();
    cell.f_raw = raw_q(1);
    cell.energy_raw = raw_u(4);
    let snapshot = cell.clone();
    let err = execute_reaction_quantum(&mut cell, 5, &mut env, &catalog, &config).unwrap_err();
    assert_eq!(
        err,
        MetabolicError::MissingEnergy {
            required_raw: u_to_raw(8),
            available_raw: u_to_raw(4),
        }
    );
    assert_eq!(cell, snapshot);

    // Energy storage full on photosynthesis: inputs, env, and light unchanged.
    let mut env = TestEnvironment::new()
        .with_light_raw(65_536)
        .with_local_q(ResourceKind::Nutrients, 1);
    let mut cell = new_cell();
    cell.energy_raw = raw_u(4096);
    cell.light_accumulator_raw = 65_536;
    let snapshot = cell.clone();
    let err = execute_reaction_quantum(&mut cell, 0, &mut env, &catalog, &config).unwrap_err();
    assert_eq!(
        err,
        MetabolicError::StorageFull {
            storage: StorageKind::Energy,
            capacity_raw: u_to_raw(4096),
            stored_raw: u_to_raw(4096 + 96),
        }
    );
    assert_eq!(cell, snapshot);
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q);

    // Insufficient light: N is not consumed.
    let mut env = TestEnvironment::new().with_local_q(ResourceKind::Nutrients, 1);
    let mut cell = new_cell();
    let snapshot = cell.clone();
    let err = execute_reaction_quantum(&mut cell, 0, &mut env, &catalog, &config).unwrap_err();
    assert_eq!(
        err,
        MetabolicError::InsufficientLight {
            accumulator_raw: 0,
            required_raw: 65_536,
        }
    );
    assert_eq!(cell, snapshot);
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q);

    // Reserved biomass is protected from catabolism (reaction 8).
    let mut cell = new_cell();
    cell.b_raw = raw_q(16);
    cell.m_raw = raw_q(8);
    cell.energy_raw = raw_u(1536);
    cell.start_replication(Tick::ZERO, 64, &CellConfig::default())
        .unwrap();
    // Free B = 16q - 8q reserve = 8q; trying to catabolize 1q succeeds; but a
    // synthetic state with only reserved B must reject MissingReactant.
    let mut reserved_only = cell.clone();
    reserved_only.b_raw = raw_q(8); // exactly the 8q reserve, zero free biomass
    let snapshot = reserved_only.clone();
    let err =
        execute_reaction_quantum(&mut reserved_only, 8, &mut env, &catalog, &config).unwrap_err();
    assert_eq!(
        err,
        MetabolicError::MissingReactant {
            resource: ResourceKind::Biomass,
            required_raw: q,
            available_raw: 0,
        }
    );
    assert_eq!(reserved_only, snapshot);
}

#[test]
fn typed_intents_absorb_synthesize_convert_and_errors() {
    let catalog = new_catalog();
    let config = MetabolismConfig::default();
    let q = q_to_raw(1) as i32;

    // Absorb N from field into cell pool with capacity limit.
    let mut env = TestEnvironment::new().with_local_q(ResourceKind::Nutrients, 2);
    let mut cell = new_cell();
    let effects = apply_intent(
        &mut cell,
        &ActionIntent::Absorb {
            channel: crate::CHANNEL_NUTRIENTS,
            amount: q,
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap();
    assert_eq!(
        effects,
        vec![MetabolicEffect::Absorbed {
            resource: ResourceKind::Nutrients,
            amount_raw: q_to_raw(1),
        }]
    );
    assert_eq!(cell.n_raw, raw_q(1));
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q_to_raw(1));

    // Partial absorb bounded by remaining capacity.
    env.set_local_q(ResourceKind::Nutrients, 20);
    let effects = apply_intent(
        &mut cell,
        &ActionIntent::Absorb {
            channel: crate::CHANNEL_NUTRIENTS,
            amount: raw_q(20),
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap();
    assert_eq!(
        effects,
        vec![MetabolicEffect::Absorbed {
            resource: ResourceKind::Nutrients,
            amount_raw: q_to_raw(15),
        }]
    );
    assert_eq!(cell.n_raw, raw_q(16));
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q_to_raw(5));
    let err = apply_intent(
        &mut cell,
        &ActionIntent::Absorb {
            channel: crate::CHANNEL_NUTRIENTS,
            amount: q,
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        MetabolicError::StorageFull {
            storage: StorageKind::Resource(ResourceKind::Nutrients),
            ..
        }
    ));

    // Absorb errors.
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Absorb {
                channel: 9,
                amount: q,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::UnsupportedChannel(9))
    );
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Absorb {
                channel: crate::CHANNEL_BIOMASS,
                amount: q,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::UnsupportedAbsorb(ResourceKind::Biomass))
    );
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Absorb {
                channel: crate::CHANNEL_FUEL,
                amount: 0,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::InvalidAmount(0))
    );
    assert!(matches!(
        apply_intent(
            &mut cell,
            &ActionIntent::Absorb {
                channel: crate::CHANNEL_DETRITUS,
                amount: q,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::MissingReactant {
            resource: ResourceKind::Detritus,
            ..
        })
    ));

    // Absorb D into cell pool, then digest cell D first via Convert (reaction 2).
    let mut env = TestEnvironment::new().with_local_q(ResourceKind::Detritus, 1);
    let mut cell = new_cell();
    let effects = apply_intent(
        &mut cell,
        &ActionIntent::Absorb {
            channel: crate::CHANNEL_DETRITUS,
            amount: q,
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap();
    assert!(matches!(effects[0], MetabolicEffect::Absorbed { .. }));
    assert_eq!(cell.d_raw, raw_q(1));
    assert_eq!(env.local_raw(ResourceKind::Detritus), 0);
    let e0 = cell.energy_raw;
    let effects = apply_intent(
        &mut cell,
        &ActionIntent::Convert {
            from: crate::CHANNEL_DETRITUS,
            to: crate::CHANNEL_NUTRIENTS,
            amount: q,
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap();
    match &effects[0] {
        MetabolicEffect::Reaction(effect) => {
            assert_eq!(effect.reaction_id, 2);
            assert_eq!(
                effect.cell_inputs,
                vec![(ResourceKind::Detritus, q_to_raw(1))]
            );
            assert_eq!(
                effect.local_outputs,
                vec![(ResourceKind::Nutrients, q_to_raw(1))]
            );
            assert_eq!(effect.energy_delta_raw, u_to_raw(40));
            assert_eq!(effect.heat_raw, u_to_raw(8));
        }
        other => panic!("unexpected effect {other:?}"),
    }
    assert_eq!(cell.d_raw, 0);
    assert_eq!(cell.energy_raw, e0 + raw_u(40));
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q_to_raw(1));

    // Synthesize B from F (reaction 3) and excess amount capped at 1q.
    let mut env = TestEnvironment::new();
    let mut cell = new_cell();
    cell.f_raw = raw_q(2);
    let effects = apply_intent(
        &mut cell,
        &ActionIntent::Synthesize {
            product: crate::CHANNEL_BIOMASS,
            amount: raw_q(2),
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap();
    match &effects[0] {
        MetabolicEffect::Reaction(effect) => {
            assert_eq!(effect.reaction_id, 3);
            assert_eq!(effect.quantum_raw, q_to_raw(1));
            assert_eq!(effect.cell_inputs, vec![(ResourceKind::Fuel, q_to_raw(1))]);
            assert_eq!(
                effect.cell_outputs,
                vec![(ResourceKind::Biomass, q_to_raw(1))]
            );
        }
        other => panic!("unexpected effect {other:?}"),
    }
    assert_eq!(cell.f_raw, raw_q(1));
    assert_eq!(cell.b_raw, raw_q(9));

    // Synthesize F is photosynthesis and requires light accumulator >= 1.
    let mut env = TestEnvironment::new().with_local_q(ResourceKind::Nutrients, 1);
    let mut cell = new_cell();
    let err = apply_intent(
        &mut cell,
        &ActionIntent::Synthesize {
            product: crate::CHANNEL_FUEL,
            amount: q,
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap_err();
    assert!(matches!(err, MetabolicError::InsufficientLight { .. }));
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q_to_raw(1));
    cell.light_accumulator_raw = 65_536;
    let effects = apply_intent(
        &mut cell,
        &ActionIntent::Synthesize {
            product: crate::CHANNEL_FUEL,
            amount: q,
        },
        &mut env,
        &catalog,
        &config,
    )
    .unwrap();
    assert!(matches!(
        &effects[0],
        MetabolicEffect::Reaction(effect) if effect.reaction_id == 0 && effect.light_consumed_raw == 65_536
    ));
    assert_eq!(cell.light_accumulator_raw, 0);
    assert_eq!(cell.f_raw, raw_q(1));
    assert_eq!(env.local_raw(ResourceKind::Nutrients), 0);

    // Amount below one quantum is rejected; zero is invalid.
    let mut cell = new_cell();
    cell.f_raw = raw_q(1);
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Convert {
                from: crate::CHANNEL_FUEL,
                to: crate::CHANNEL_BIOMASS,
                amount: q - 1,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::AmountBelowQuantum { amount_raw: q - 1 })
    );
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Convert {
                from: crate::CHANNEL_FUEL,
                to: crate::CHANNEL_BIOMASS,
                amount: 0,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::InvalidAmount(0))
    );
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Synthesize {
                product: crate::CHANNEL_NUTRIENTS,
                amount: q,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::AmbiguousReaction {
            from: None,
            to: None,
            product: Some(ResourceKind::Nutrients),
        })
    );
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Synthesize {
                product: crate::CHANNEL_DETRITUS,
                amount: q,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::UnknownSynthesis {
            product: ResourceKind::Detritus,
        })
    );

    // Non-metabolic intents and dead cells.
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Move {
                heading: 0,
                distance: 0,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::UnsupportedIntent { action: "Move" })
    );
    cell.mark_dead(vitagene_cell::DeathCause::UserCommand);
    assert_eq!(
        apply_intent(
            &mut cell,
            &ActionIntent::Convert {
                from: crate::CHANNEL_FUEL,
                to: crate::CHANNEL_BIOMASS,
                amount: q,
            },
            &mut env,
            &catalog,
            &config,
        ),
        Err(MetabolicError::CellDead(cell.id))
    );
}

#[test]
fn step_metabolism_uses_canonical_order_and_earlier_products_same_tick() {
    let catalog = new_catalog();
    let config = MetabolismConfig::default();
    let mut cell = new_cell();
    let mut env = TestEnvironment::new()
        .with_light_raw(65_536)
        .with_local_q(ResourceKind::Nutrients, 2);

    // Requests out of order and duplicated: canonical order runs 0 then 3.
    let report = step_metabolism(&mut cell, &[3, 0, 0], &mut env, &catalog, &config).unwrap();
    assert_eq!(report.outcomes.len(), 2);
    let ids: Vec<u8> = report.executed().map(|effect| effect.reaction_id).collect();
    assert_eq!(ids, vec![0, 3]);
    assert_eq!(cell.b_raw, raw_q(9));
    assert_eq!(cell.f_raw, 0);
    assert_eq!(cell.energy_raw, raw_u(512 + 96));
    assert_eq!(cell.light_accumulator_raw, 0);
    assert_eq!(env.local_raw(ResourceKind::Nutrients), q_to_raw(1));

    // Unknown and environment-only reactions are reported rejected in id order.
    let report = step_metabolism(&mut cell, &[7, 99], &mut env, &catalog, &config).unwrap();
    assert_eq!(report.executed().count(), 0);
    let errors: Vec<&MetabolicError> = report.rejected().collect();
    assert_eq!(
        errors,
        vec![
            &MetabolicError::UnsupportedReaction(7),
            &MetabolicError::UnknownReaction(99),
        ]
    );

    // Reaction 1 can use F produced earlier in the same tick (0 then 1).
    let mut cell = new_cell();
    let mut env = TestEnvironment::new()
        .with_light_raw(65_536)
        .with_local_q(ResourceKind::Nutrients, 1);
    let report = step_metabolism(&mut cell, &[1, 0], &mut env, &catalog, &config).unwrap();
    let ids: Vec<u8> = report.executed().map(|effect| effect.reaction_id).collect();
    // Order is 0, 1; reaction 1 consumes the F from reaction 0.
    assert_eq!(ids, vec![0, 1]);
    assert_eq!(cell.f_raw, 0);
    assert_eq!(cell.n_raw, raw_q(1));
    assert_eq!(cell.energy_raw, raw_u(512 + 96 + 56));
    assert_eq!(env.local_raw(ResourceKind::Nutrients), 0);

    // Dead cells cannot run a metabolic tick.
    cell.mark_dead(vitagene_cell::DeathCause::MembraneRuptured);
    assert_eq!(
        step_metabolism(&mut cell, &[0], &mut env, &catalog, &config),
        Err(MetabolicError::CellDead(cell.id))
    );
}

#[test]
fn death_return_closes_ledgers_with_heat() {
    let mut store = CellStore::new();
    let id = store
        .spawn(
            GenomeId::new(1),
            Vec2::ZERO,
            Tick::ZERO,
            &CellConfig::default(),
        )
        .unwrap();
    let env = TestEnvironment::new();
    {
        let cell = store.get_mut(id).unwrap();
        cell.energy_raw = raw_u(100);
        cell.n_raw = raw_q(2);
        cell.f_raw = raw_q(3);
        cell.b_raw = raw_q(10);
        cell.m_raw = raw_q(5);
        cell.d_raw = raw_q(1);
        cell.x_raw = raw_q(4);
    }
    let matter_before = MatterLedger::from_world(&store, &env);
    let mut energy_before = EnergyLedger::new();
    energy_before.free_energy_raw = store.total_energy_raw();
    energy_before.sync_matter(&matter_before);

    let outcome = store.kill_cell(id, DeathCause::Environmental).unwrap();
    assert!(outcome.is_matter_conserved());
    assert!(outcome.is_energy_conserved());
    assert_eq!(outcome.to_detritus_q, q_to_raw(19));
    assert_eq!(outcome.heat_raw, u_to_raw(148));

    // Apply the death return to a post-world ledger representation.
    let mut after_matter = MatterLedger::new();
    after_matter.add_fields_raw(ResourceKind::Nutrients, outcome.to_field_nutrients_q);
    after_matter.add_fields_raw(ResourceKind::Toxin, outcome.to_field_toxin_q);
    after_matter.add_detritus_raw(ResourceKind::Detritus, outcome.to_detritus_q);
    let mut energy_after = EnergyLedger::new();
    energy_after.free_energy_raw = 0;
    energy_after.sync_matter(&after_matter);
    energy_after.record_heat(outcome.heat_raw);
    let audit = AuditReport::between(&matter_before, &after_matter, &energy_before, &energy_after);
    assert!(audit.is_matter_conserved());
    assert!(audit.is_energy_conserved());
    // Per-resource totals: N/X move cells->fields with zero net change; B/M/D
    // become detritus (+18q D); B/M/F disappear from their own channels.
    assert_eq!(audit.channel(ResourceKind::Nutrients).imbalance_raw, 0);
    assert_eq!(
        audit.channel(ResourceKind::Detritus).imbalance_raw,
        q_to_raw(18)
    );
    assert_eq!(audit.channel(ResourceKind::Toxin).imbalance_raw, 0);
    assert_eq!(
        audit.channel(ResourceKind::Biomass).imbalance_raw,
        -q_to_raw(10)
    );
    assert_eq!(
        audit.channel(ResourceKind::Membrane).imbalance_raw,
        -q_to_raw(5)
    );
    assert_eq!(
        audit.channel(ResourceKind::Fuel).imbalance_raw,
        -q_to_raw(3)
    );
    assert_eq!(
        audit.channel(ResourceKind::Nutrients).before_raw,
        q_to_raw(2)
    );
    assert_eq!(
        audit.channel(ResourceKind::Nutrients).after_raw,
        q_to_raw(2)
    );
    assert_eq!(audit.total_matter_before_raw, q_to_raw(25));
    assert_eq!(audit.total_matter_after_raw, q_to_raw(25));
}

#[test]
fn cell_and_metabolism_defaults_agree_if_an_initial_cell_is_assembled() {
    let cell_config = CellConfig::default();
    let met = MetabolismConfig::default();
    assert_eq!(
        i64::from(cell_config.initial_energy_raw),
        met.start_energy_raw
    );
    assert_eq!(
        i64::from(cell_config.initial_biomass_raw),
        met.start_biomass_raw
    );
    assert_eq!(
        i64::from(cell_config.initial_membrane_raw),
        met.start_membrane_raw
    );
    assert_eq!(met.start_raw(ResourceKind::Fuel), 0);
    assert_eq!(met.start_raw(ResourceKind::Nutrients), 0);
    assert_eq!(met.start_raw(ResourceKind::Detritus), 0);
    assert_eq!(met.start_raw(ResourceKind::Toxin), 0);
    met.validate().unwrap();
}

#[test]
fn potential_ledger_and_energy_ledger_helpers() {
    let totals = [
        q_to_raw(2),
        q_to_raw(1),
        q_to_raw(3),
        q_to_raw(4),
        q_to_raw(5),
        q_to_raw(6),
    ];
    let ledger = crate::PotentialLedger::from_kind_totals(totals);
    assert_eq!(ledger.matter_raw_for(ResourceKind::Fuel), q_to_raw(1));
    assert_eq!(ledger.potential_for(ResourceKind::Nutrients), 0);
    assert_eq!(ledger.potential_for(ResourceKind::Fuel), u_to_raw(64));
    assert_eq!(
        ledger.potential_for(ResourceKind::Biomass),
        u_to_raw(48 * 3)
    );
    assert_eq!(
        ledger.potential_for(ResourceKind::Membrane),
        u_to_raw(48 * 4)
    );
    assert_eq!(
        ledger.potential_for(ResourceKind::Detritus),
        u_to_raw(48 * 5)
    );
    assert_eq!(ledger.potential_for(ResourceKind::Toxin), u_to_raw(32 * 6));
    let expected_total = u_to_raw(64 + 48 * 3 + 48 * 4 + 48 * 5 + 32 * 6);
    assert_eq!(ledger.total_raw(), expected_total);

    let mut energy = EnergyLedger::new();
    energy.free_energy_raw = u_to_raw(100);
    energy.transport_raw = u_to_raw(5);
    energy.pending_raw = u_to_raw(7);
    energy.sync_matter(&MatterLedger::new());
    assert_eq!(energy.pool_total_raw(), u_to_raw(112));
    energy.record_external_input(u_to_raw(50));
    energy.record_heat(u_to_raw(10));
    energy.record_export(u_to_raw(2));
    // initial 100+112? residual against initial pool 112:
    // 112 + 50 - 112 - 10 - 2 = 38.
    assert_eq!(
        energy.conservation_residual_raw(u_to_raw(112)),
        u_to_raw(38)
    );

    // MatterLedger buckets sum correctly.
    let mut matter = MatterLedger::new();
    matter.add_fields_raw(ResourceKind::Nutrients, 10);
    matter.add_cells_raw(ResourceKind::Nutrients, 20);
    matter.add_detritus_raw(ResourceKind::Nutrients, 30);
    matter.add_transport_raw(ResourceKind::Nutrients, 40);
    matter.add_pending_raw(ResourceKind::Nutrients, 50);
    assert_eq!(matter.total_for(ResourceKind::Nutrients), 150);
    assert_eq!(matter.total_matter_raw(), 150);
}

#[test]
fn digestion_rejects_overflow_before_withdrawing_local_reactants() {
    let catalog = new_catalog();
    let config = MetabolismConfig::default();
    let intent = ActionIntent::Convert {
        from: ResourceKind::Detritus.channel(),
        to: ResourceKind::Nutrients.channel(),
        amount: raw_q(1),
    };
    let cell_before = new_cell();
    let env_before = TestEnvironment::new()
        .with_local_q(ResourceKind::Detritus, 1)
        .with_local_raw(ResourceKind::Nutrients, i64::MAX - q_to_raw(1) + 1);
    for compact in [false, true] {
        let mut cell = cell_before.clone();
        let mut env = env_before.clone();
        let error = if compact {
            apply_intent_compact(&mut cell, &intent, &mut env, &catalog, &config).unwrap_err()
        } else {
            apply_intent(&mut cell, &intent, &mut env, &catalog, &config).unwrap_err()
        };
        assert!(matches!(
            error,
            MetabolicError::StorageFull {
                storage: StorageKind::Resource(ResourceKind::Nutrients),
                ..
            }
        ));
        assert_eq!(cell, cell_before);
        assert_eq!(env, env_before);
    }
}

#[test]
fn compact_intent_matches_full_effects_and_state() {
    let catalog = new_catalog();
    let config = MetabolismConfig::default();
    let env = TestEnvironment::new()
        .with_light_raw(65_536)
        .with_local_q(ResourceKind::Nutrients, 10)
        .with_local_q(ResourceKind::Detritus, 10)
        .with_local_q(ResourceKind::Toxin, 10);
    let mut base = new_cell();
    base.energy_raw = raw_u(512);
    base.light_accumulator_raw = 65_536;
    base.n_raw = raw_q(2);
    base.f_raw = raw_q(3);
    base.b_raw = raw_q(4);
    base.m_raw = raw_q(2);
    base.d_raw = raw_q(1);
    base.x_raw = raw_q(1);
    let intents = [
        ActionIntent::Convert {
            from: 0,
            to: 1,
            amount: raw_q(1),
        },
        ActionIntent::Synthesize {
            product: 2,
            amount: raw_q(1),
        },
        ActionIntent::Synthesize {
            product: 3,
            amount: raw_q(1),
        },
        ActionIntent::Absorb {
            channel: 0,
            amount: raw_q(1),
        },
        ActionIntent::Absorb {
            channel: 2,
            amount: raw_q(1),
        },
        ActionIntent::Convert {
            from: 1,
            to: 0,
            amount: raw_q(1),
        },
        ActionIntent::Convert {
            from: 0,
            to: 1,
            amount: 1,
        },
        ActionIntent::Move {
            heading: 0,
            distance: 1,
        },
    ];
    for intent in intents {
        let mut cell_full = base.clone();
        let mut cell_compact = base.clone();
        let mut env_full = env.clone();
        let mut env_compact = env.clone();
        let full = apply_intent(&mut cell_full, &intent, &mut env_full, &catalog, &config);
        let compact = apply_intent_compact(
            &mut cell_compact,
            &intent,
            &mut env_compact,
            &catalog,
            &config,
        );
        assert_eq!(
            full.is_ok(),
            compact.is_ok(),
            "success mismatch for {intent:?}"
        );
        match (full, compact) {
            (Ok(effects), Ok(summary)) => {
                assert_eq!(cell_full, cell_compact, "cell state for {intent:?}");
                assert_eq!(env_full, env_compact, "environment for {intent:?}");
                let mut reaction_heat = 0i64;
                let mut reaction_external = 0i64;
                let mut reaction_weighted = 0i128;
                let mut has_reaction = false;
                for effect in &effects {
                    if let MetabolicEffect::Reaction(reaction) = effect {
                        has_reaction = true;
                        reaction_heat = reaction.heat_raw;
                        reaction_external = reaction.external_energy_raw;
                        let mut weighted = 0i128;
                        for (resource, amount) in reaction
                            .cell_inputs
                            .iter()
                            .chain(reaction.local_inputs.iter())
                        {
                            weighted -=
                                i128::from(*amount) * i128::from(resource.potential_u_per_q());
                        }
                        for (resource, amount) in reaction
                            .cell_outputs
                            .iter()
                            .chain(reaction.local_outputs.iter())
                        {
                            weighted +=
                                i128::from(*amount) * i128::from(resource.potential_u_per_q());
                        }
                        reaction_weighted = weighted;
                    }
                }
                assert_eq!(summary.reaction_id.is_some(), has_reaction);
                assert_eq!(summary.heat_raw, reaction_heat);
                assert_eq!(summary.external_energy_raw, reaction_external);
                assert_eq!(summary.weighted_matter_delta, reaction_weighted);
            }
            (Err(full_error), Err(compact_error)) => {
                assert_eq!(full_error.to_string(), compact_error.to_string());
                assert_eq!(cell_full, cell_compact);
                assert_eq!(env_full, env_compact);
            }
            _ => unreachable!("success mismatch checked above"),
        }
    }
}
