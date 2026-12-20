//! ADR-0034. Local exchanges and their independent mass and energy ledgers.
use super::*;
use crate::Ruleset;
use vitagene_metabolism::{REACTION_DECOMPOSITION, U_RAW};
use vitagene_world::WorldConfig;

const Q: i32 = Fx::ONE_RAW;
const REST: &str = "GENE Wait\n HALT\nEND\n";
const COLLECT: &str = "GENE Collect\n LOAD R0, #1\n CONVERT R0, 4, 0\nEND\n";
const PHOTO: ActionIntent = convert(0, 1);
const RESPIRATION: ActionIntent = convert(1, 0);

const fn convert(from: u8, to: u8) -> ActionIntent {
    ActionIntent::Convert {
        from,
        to,
        amount: Q,
    }
}

fn config(oxygen: i32, carbon: i32) -> SimConfig {
    let mut config = SimConfig {
        ruleset: Ruleset::EcologyV4,
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4),
        nutrients_uniform_raw: 0,
        light_uniform_raw: 0,
        ..SimConfig::default()
    };
    config.physics.contact_stiffness = Fx::ZERO;
    config.physics.contact_damping = Fx::ZERO;
    config.abiotic.oxygen_uniform_raw = oxygen;
    config.abiotic.carbon_dioxide_uniform_raw = carbon;
    config.abiotic.decomposition_rate_q16 = Fx::ZERO;
    config.chemistry = config
        .chemistry
        .with_diffusion_rate(FieldChannel::Nutrients, Fx::ZERO)
        .with_diffusion_rate(FieldChannel::Oxygen, Fx::ZERO)
        .with_diffusion_rate(FieldChannel::CarbonDioxide, Fx::ZERO);
    config
}

fn build(mut config: SimConfig, programs: &[&str]) -> Simulation {
    config.initial_cells = programs.len() as u32;
    let genomes: Vec<_> = programs
        .iter()
        .map(|source| assemble(source).unwrap())
        .collect();
    let positions = vec![Vec2::from_ints(2, 2); programs.len()];
    Simulation::new_with_founders_at(config, &genomes, Some(&positions)).unwrap()
}

/// One real metabolic window without VM or maintenance costs.
fn window(sim: &mut Simulation, cell: u64, intents: &[ActionIntent]) {
    sim.gas_activity.clear();
    let id = CellId(cell);
    let queue = intents
        .iter()
        .enumerate()
        .map(|(ordinal, &intent)| ActionEnvelope::new(sim.tick, id, ordinal as u16, intent))
        .collect();
    sim.pending_metabolic.insert(id, queue);
    let before = sim.gas_inventory().unwrap().closed_sums();
    sim.accumulate_light_and_apply_pending(None).unwrap();
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), before);
    assert!(sim.audit().balanced);
}

fn site(sim: &Simulation) -> [i32; 3] {
    [
        FieldChannel::Oxygen,
        FieldChannel::CarbonDioxide,
        FieldChannel::Nutrients,
    ]
    .map(|channel| sim.world.get_field(channel, 2, 2).raw())
}

#[test]
fn one_light_charge_survives_sunset_once_then_waits_for_dawn() {
    let mut config = config(0, Q);
    config.nutrients_uniform_raw = Q;
    let mut sim = build(config, &[REST]);
    let energy = sim.audit().cell_free_energy_raw;
    let series = [RESPIRATION, PHOTO, PHOTO];
    window(&mut sim, 1, &series);
    assert_eq!(sim.external_energy_input_raw, 0);
    assert_eq!(sim.heat_raw, 0);
    sim.world.fill_field(FieldChannel::Light, Fx::ONE);
    window(&mut sim, 1, &[]);
    sim.world.fill_field(FieldChannel::Light, Fx::ZERO);
    window(&mut sim, 1, &series);
    assert_eq!(site(&sim), [0, Q, 0]);
    let cell = sim.cells.get(CellId(1)).unwrap();
    assert_eq!(
        (cell.n_raw, cell.f_raw, cell.light_accumulator_raw),
        (Q, 0, 0)
    );
    let flows = &sim.gas_activity().flows;
    assert_eq!(flows.len(), 2);
    assert_eq!(
        (flows[0].reaction_id, flows[1].reaction_id),
        (REACTION_PHOTOSYNTHESIS, REACTION_RESPIRATION)
    );
    assert!(
        flows
            .iter()
            .all(|f| f.amount_raw == Q_RAW && f.failure.is_none())
    );
    for _ in 0..8 {
        window(&mut sim, 1, &series);
        assert_eq!(sim.external_energy_input_raw, 176 * U_RAW);
        assert_eq!(sim.audit().cell_free_energy_raw - energy, 152 * U_RAW);
        assert_eq!(sim.heat_raw, 24 * U_RAW);
    }
    sim.world.fill_field(FieldChannel::Light, Fx::ONE);
    window(&mut sim, 1, &[PHOTO]);
    assert_eq!(site(&sim), [Q, 0, 0]);
    assert_eq!(sim.external_energy_input_raw, 352 * U_RAW);
    assert_eq!(sim.audit().cell_free_energy_raw - energy, 248 * U_RAW);
    assert_eq!(sim.heat_raw, 40 * U_RAW);
}

#[test]
fn rejected_photosynthesis_retains_charge_and_every_input() {
    for (oxygen, carbon, nutrients, failure) in [
        (0, Q - 1, Q, GasFailure::CarbonDioxide),
        (i32::MAX - Q + 1, Q, Q, GasFailure::GasCapacity),
        (0, Q, Q - 1, GasFailure::Reaction),
        (0, Q, Q, GasFailure::Temperature),
        (0, Q, Q, GasFailure::Reaction),
    ] {
        let mut config = config(oxygen, carbon);
        config.nutrients_uniform_raw = nutrients;
        config.light_uniform_raw = Q;
        if failure == GasFailure::Temperature {
            config.abiotic.temperature.reaction_min_factor_raw = 0;
            config.temperature_uniform_raw = config.abiotic.temperature.safe_min_raw;
        }
        if failure == GasFailure::Reaction && nutrients == Q {
            config.metabolism.max_energy_raw = config.metabolism.start_energy_raw;
        }
        let mut sim = build(config, &[REST]);
        let inventory = sim.gas_inventory();
        window(&mut sim, 1, &[PHOTO]);
        assert_eq!(sim.gas_inventory(), inventory);
        let cell = sim.cells.get(CellId(1)).unwrap();
        assert_eq!((cell.light_accumulator_raw, cell.f_raw), (Q, 0));
        assert_eq!((sim.heat_raw, sim.external_energy_input_raw), (0, 0));
        assert_eq!(sim.gas_activity().flows.len(), 1);
        let flow = sim.gas_activity().flows[0];
        assert_eq!((flow.amount_raw, flow.failure), (0, Some(failure)));
    }
}

#[test]
fn all_four_cell_routes_back_to_n_consume_exactly_one_local_oxygen() {
    for (channel, reaction, energy_u, heat_u) in [
        (1, REACTION_RESPIRATION, 56, 8),
        (4, REACTION_DIGESTION, 40, 8),
        (5, REACTION_DETOXIFICATION, -8, 40),
        (2, REACTION_BIOMASS_CATABOLISM, 32, 16),
    ] {
        let mut config = config(Q, 0);
        config.initial_fuel_raw_per_cell = Q_RAW;
        config.initial_detritus_raw_per_cell = Q_RAW;
        config.toxins_uniform_raw = Q;
        let mut sim = build(config, &[REST]);
        if channel != 2 {
            window(&mut sim, 1, &[ActionIntent::Absorb { channel, amount: Q }]);
            assert_eq!(
                sim.gas_activity().detritus_absorbed_raw,
                if channel == 4 { Q_RAW } else { 0 }
            );
        }
        let energy = sim.audit().cell_free_energy_raw;
        let action = convert(channel, 0);
        // Neighbours have oxygen. The local site alone must supply this cell.
        for (oxygen, carbon, failure) in [
            (Q - 1, 0, GasFailure::Oxygen),
            (Q, i32::MAX - Q + 1, GasFailure::GasCapacity),
            (0, i32::MAX, GasFailure::GasCapacity),
        ] {
            sim.world
                .set_field(FieldChannel::Oxygen, 2, 2, Fx::from_raw(oxygen));
            sim.world
                .set_field(FieldChannel::CarbonDioxide, 2, 2, Fx::from_raw(carbon));
            let before = sim.gas_inventory();
            window(&mut sim, 1, &[action]);
            assert_eq!(sim.gas_inventory(), before);
            assert_eq!(sim.gas_activity().flows[0].failure, Some(failure));
            assert_eq!(sim.heat_raw, 0);
        }
        sim.world.set_field(FieldChannel::Oxygen, 2, 2, Fx::ONE);
        sim.world
            .set_field(FieldChannel::CarbonDioxide, 2, 2, Fx::ZERO);
        window(&mut sim, 1, &[action]);
        let flow = sim.gas_activity().flows[0];
        assert_eq!(
            (flow.reaction_id, flow.amount_raw, flow.failure),
            (reaction, Q_RAW, None)
        );
        let local = if reaction == REACTION_DIGESTION { Q } else { 0 };
        assert_eq!(site(&sim), [0, Q, local]);
        assert_eq!(sim.cells.get(CellId(1)).unwrap().n_raw, Q - local);
        assert_eq!(sim.audit().cell_free_energy_raw - energy, energy_u * U_RAW);
        assert_eq!(sim.heat_raw, heat_u * U_RAW);
    }
}

#[test]
fn empty_reactants_or_insufficient_free_energy_do_not_inflate_gas_shortages() {
    let mut config = config(0, 0);
    config.toxins_uniform_raw = Q;
    config.cell.initial_energy_raw = 1;
    let mut sim = build(config, &[REST]);
    window(
        &mut sim,
        1,
        &[
            ActionIntent::Absorb {
                channel: 5,
                amount: Q,
            },
            PHOTO,
            RESPIRATION,
            convert(4, 0),
            convert(5, 0),
            ActionIntent::Convert {
                from: 2,
                to: 0,
                amount: Q - 1,
            },
        ],
    );
    assert_eq!(sim.gas_activity().flows.len(), 5);
    assert!(
        sim.gas_activity()
            .flows
            .iter()
            .all(|f| f.failure == Some(GasFailure::Reaction))
    );
    assert_eq!(sim.cells.get(CellId(1)).unwrap().x_raw, Q);
    assert_eq!(sim.heat_raw, 0);
}

#[test]
fn last_oxygen_goes_to_first_cell_even_across_worker_counts_and_loser_pays_vm_cost() {
    let run = |workers| {
        let mut config = config(Q, 0);
        config.initial_detritus_raw_per_cell = 2 * Q_RAW;
        let mut sim = build(config, &[COLLECT, COLLECT]);
        sim.set_execution_runtime(ExecutionRuntime::new(workers, 1).unwrap())
            .unwrap();
        let sums = sim.gas_inventory().unwrap().closed_sums();
        let energy = sim.cells.get(CellId(2)).unwrap().energy_raw;
        sim.run_ticks(6).unwrap();
        let flows = &sim.gas_activity().flows;
        assert_eq!(flows.len(), 2);
        assert_eq!(
            (flows[0].cell_id, flows[0].amount_raw),
            (Some(CellId(1)), Q_RAW)
        );
        assert_eq!(
            (flows[1].cell_id, flows[1].failure),
            (Some(CellId(2)), Some(GasFailure::Oxygen))
        );
        assert_eq!(sim.organic_detritus[2 * 8 + 2], Q_RAW);
        assert_eq!(sim.gas_activity().detritus_absorbed_raw, 0);
        assert_eq!(site(&sim), [0, Q, Q]);
        let costs = sim.counters.vm_energy_spent_raw + sim.counters.maintenance_paid_raw;
        assert!(sim.counters.vm_energy_spent_raw > 0);
        assert_eq!(
            i64::from(energy - sim.cells.get(CellId(2)).unwrap().energy_raw) * 2,
            costs
        );
        assert_eq!(sim.heat_raw, costs + 8 * U_RAW);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
        assert!(sim.audit().balanced);
        (sim.state_hash(), sim.gas_activity().clone())
    };
    assert_eq!(run(1), run(2));
}

#[test]
fn portable_fork_keeps_both_pending_requests_for_one_last_oxygen() {
    use crate::{HOST_BRANCH_ID, HOST_WORLD_ID};
    use tempfile::TempDir;
    use vitagene_persistence::{CommitRequest, VgsImportOptions, WorldRepository};
    use vitagene_protocol::BranchId;

    let mut cfg = config(Q, 0);
    cfg.initial_detritus_raw_per_cell = 2 * Q_RAW;
    let mut sim = build(cfg, &[COLLECT, COLLECT]);
    sim.run_ticks(5).unwrap();
    assert_eq!(site(&sim)[0], Q);
    assert_eq!(sim.pending_metabolic.len(), 2);
    let dir = TempDir::new().unwrap();
    let src = WorldRepository::open(dir.path().join("before")).unwrap();
    let snap = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let request = CommitRequest::manual(HOST_BRANCH_ID, None, "pending").with_pinned(true);
    let point = src.commit_snapshot_v2(&snap, request).unwrap();
    let path = dir.path().join("last-oxygen.vgs");
    src.export_vgs_v2(&[point], &path).unwrap();
    let dest = WorldRepository::open(dir.path().join("after")).unwrap();
    dest.import_vgs(&path, &VgsImportOptions::default())
        .unwrap();
    let branch = BranchId::from_u128(77);
    dest.create_branch(branch, "fork", Some(point)).unwrap();
    let saved = dest
        .load_checkpoint_v2(dest.branch_head(branch).unwrap().unwrap())
        .unwrap();
    let mut fork = Simulation::from_snapshot_v2(&saved).unwrap();
    fork.set_execution_runtime(ExecutionRuntime::new(2, 1).unwrap())
        .unwrap();
    sim.step().unwrap();
    fork.step().unwrap();
    assert_eq!(site(&fork), [0, Q, Q]);
    assert_eq!(fork.gas_activity().flows[0].cell_id, Some(CellId(1)));
    assert_eq!(
        fork.gas_activity().flows[1].failure,
        Some(GasFailure::Oxygen)
    );
    assert_eq!(fork.gas_activity(), sim.gas_activity());
    assert_eq!(fork.state_hash(), sim.state_hash());
}

#[test]
fn three_portions_from_light_to_bite_death_two_recyclers_and_regrowth() {
    let mut config = config(0, 3 * Q);
    config.nutrients_uniform_raw = 3 * Q;
    config.light_uniform_raw = Q;
    config.abiotic.decomposition_rate_q16 = Fx::ONE;
    let mut sim = build(config, &[REST, REST, REST, REST]);
    let sums = sim.gas_inventory().unwrap().closed_sums();
    let energy = sim.audit().cell_free_energy_raw;
    let tissue = ActionIntent::Synthesize {
        product: 2,
        amount: Q,
    };
    for _ in 0..3 {
        window(&mut sim, 1, &[PHOTO]);
    }
    assert_eq!(site(&sim), [3 * Q, 0, 0]);
    let heat = sim.heat_raw;
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick,
        CellId(2),
        0,
        ActionIntent::Digest {
            target: 0,
            amount: Q,
        },
    )])
    .unwrap();
    // The full bite also removes 1B and 1M from the original 12q body.
    let bite = sim.gas_activity().bites[0];
    assert_eq!(
        (bite.fuel_raw, bite.biomass_raw, bite.membrane_raw),
        (Q_RAW, Q_RAW, Q_RAW)
    );
    let contact_heat = sim.heat_raw - heat;
    window(&mut sim, 1, &[tissue]);
    window(&mut sim, 1, &[tissue]);
    window(&mut sim, 2, &[RESPIRATION]);
    assert_eq!(site(&sim), [2 * Q, Q, 0]);
    let death_heat = i64::from(sim.cells.get(CellId(1)).unwrap().energy_raw);
    sim.kill_cell(CellId(1), DeathCause::UserCommand).unwrap();
    assert_eq!(sim.audit().matter_detritus_pool_raw, 12 * Q_RAW);
    window(&mut sim, 3, &[convert(4, 0)]);
    assert_eq!(site(&sim), [Q, 2 * Q, Q]);
    sim.abiotic_decomposition_step().unwrap();
    assert_eq!(site(&sim), [0, 3 * Q, 2 * Q]);
    assert_eq!(sim.audit().matter_detritus_pool_raw, 10 * Q_RAW);
    assert_eq!(sim.cells.get(CellId(2)).unwrap().n_raw, Q);
    assert_eq!(sim.external_energy_input_raw, 528 * U_RAW);
    assert_eq!(sim.heat_raw - contact_heat - death_heat, 144 * U_RAW);
    assert_eq!(
        sim.audit().cell_free_energy_raw + contact_heat + death_heat - energy,
        384 * U_RAW
    );
    window(&mut sim, 4, &[PHOTO]);
    assert_eq!(site(&sim), [Q, 2 * Q, Q]);
    assert_eq!(sim.cells.get(CellId(4)).unwrap().f_raw, Q);
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
}

#[test]
fn real_kill_leaves_one_finite_pool_for_two_collectors_the_environment_and_new_growth() {
    let attack =
        "GENE Once\n LOAD R1, #1\n DIGEST R0, R1\n PUNCTURE R0\n PUNCTURE R0\n SILENCE Once\nEND\n";
    let grow = "GENE Grow\n LOAD R0, #1\n CONVERT R0, 0, 1\n SYNTHESIZE 2, R0\nEND\n";
    for (rate, oxygen, collector, abiotic, consumed, grown) in [
        (Fx::HALF, 9 * Q, COLLECT, 27 * Q / 4, 2 * Q, Q),
        (Fx::HALF, 0, COLLECT, 0, 0, 0),
        (Fx::HALF, 9 * Q, REST, 27 * Q / 4, 0, Q),
        (Fx::ZERO, 9 * Q, COLLECT, 0, 2 * Q, 0),
        (Fx::ONE, 9 * Q, COLLECT, 9 * Q, 0, Q),
    ] {
        let mut config = config(oxygen, 0);
        config.light_uniform_raw = Q;
        config.abiotic.decomposition_rate_q16 = rate;
        let mut sim = build(config, &[attack, REST, collector, collector, grow]);
        let sums = sim.gas_inventory().unwrap().closed_sums();
        assert_eq!(sim.audit().matter_detritus_pool_raw, 0);
        sim.run_ticks(2).unwrap();
        assert!(sim.cells.get(CellId(2)).is_none());
        let bite = sim.gas_activity().bites[0];
        assert_eq!(bite.biomass_raw + bite.membrane_raw, 3 * Q_RAW);
        assert_eq!(sim.audit().matter_detritus_pool_raw, 9 * Q_RAW);
        let initial_b = sim.cells.get(CellId(5)).unwrap().b_raw;
        let base_heat =
            sim.heat_raw - sim.counters.maintenance_paid_raw - sim.counters.vm_energy_spent_raw;
        sim.run_ticks(4).unwrap();
        assert_eq!(sim.counters.decomposition_processed_raw, i64::from(abiotic));
        let returned = abiotic + consumed;
        assert_eq!(
            sim.audit().matter_detritus_pool_raw,
            i64::from(9 * Q - returned)
        );
        assert_eq!(
            site(&sim),
            [
                oxygen - returned + grown,
                returned - grown,
                returned - grown
            ]
        );
        assert_eq!(sim.cells.get(CellId(5)).unwrap().b_raw - initial_b, grown);
        let variable_heat = sim.heat_raw
            - base_heat
            - sim.counters.maintenance_paid_raw
            - sim.counters.vm_energy_spent_raw;
        assert_eq!(
            variable_heat,
            i64::from(48 * abiotic + 8 * consumed + 32 * grown) * U_RAW / Q_RAW
        );
        if rate == Fx::ZERO {
            // SYNTHESIZE gives the grower priority over both collectors.
            // With no earlier abiotic return, it sees their N next window.
            sim.run_ticks(6).unwrap();
            assert_eq!(sim.cells.get(CellId(5)).unwrap().b_raw - initial_b, Q);
        }
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
        assert!(sim.audit().balanced);
    }
}

#[test]
fn rejected_ledger_or_full_nutrient_field_keeps_every_local_resource() {
    let mut cfg = config(Q, 0);
    cfg.initial_detritus_raw_per_cell = Q_RAW;
    cfg.abiotic.decomposition_rate_q16 = Fx::ONE;
    // The shared overflow check also protects rules 2 and 3. No debit or
    // nutrient deposit is legal if the ledger cannot record the operation.
    for ruleset in [Ruleset::Ecology, Ruleset::EcologyV3, Ruleset::EcologyV4] {
        let mut sim = build(
            SimConfig {
                ruleset,
                ..cfg.clone()
            },
            &[REST],
        );
        sim.counters.decomposition_processed_raw = i64::MAX;
        let before = sim.state_hash();
        assert!(matches!(
            sim.abiotic_decomposition_step(),
            Err(SimError::Overflow("decomposition ledger"))
        ));
        assert_eq!(sim.state_hash(), before);
        assert!(sim.gas_activity().flows.is_empty());
        assert_eq!(sim.heat_raw, 0);
        assert!(sim.audit().balanced);
    }

    cfg.nutrients_uniform_raw = i32::MAX;
    let mut sim = build(cfg, &[REST]);
    let before = sim.gas_inventory();
    window(&mut sim, 1, &[convert(4, 0)]);
    assert_eq!(
        sim.gas_activity().flows[0].failure,
        Some(GasFailure::Reaction)
    );
    assert_eq!(sim.gas_inventory(), before);
    assert_eq!(sim.heat_raw, 0);
}

#[test]
fn previous_rules_keep_the_old_fractional_floor_and_ignore_empty_gas_fields() {
    for ruleset in [Ruleset::Legacy, Ruleset::Ecology, Ruleset::EcologyV3] {
        let mut cfg = config(0, 0);
        cfg.ruleset = ruleset;
        cfg.initial_detritus_raw_per_cell = 1;
        cfg.abiotic.decomposition_rate_q16 = Fx::HALF;
        cfg.nutrients_uniform_raw = Q;
        cfg.light_uniform_raw = Q;
        let mut sim = build(cfg, &["GENE Sun\n LOAD R0, #1\n CONVERT R0, 0, 1\nEND\n"]);
        sim.run_ticks(6).unwrap();
        assert!(sim.organic_detritus.iter().all(|&d| d == 1));
        assert_eq!(sim.cells.get(CellId(1)).unwrap().f_raw, Q);
        assert_eq!(site(&sim), [0, 0, 0]);
        assert!(sim.gas_activity().flows.is_empty());
        assert!(sim.audit().balanced);
    }
}

#[test]
fn mineralization_clips_fractional_gas_and_n_capacity_then_resumes_after_inflow() {
    for (oxygen, carbon, nutrients, failure) in [
        (3, 0, 0, GasFailure::Oxygen),
        (Q, i32::MAX - 3, 0, GasFailure::GasCapacity),
        (Q, 0, i32::MAX - 3, GasFailure::Reaction),
    ] {
        let mut config = config(oxygen, carbon);
        config.nutrients_uniform_raw = nutrients;
        config.initial_detritus_raw_per_cell = 4;
        config.abiotic.decomposition_rate_q16 = Fx::ONE;
        let mut sim = build(config, &[REST]);
        let sums = sim.gas_inventory().unwrap().closed_sums();
        sim.abiotic_decomposition_step().unwrap();
        assert_eq!(site(&sim), [oxygen - 3, carbon + 3, nutrients + 3]);
        assert!(sim.organic_detritus.iter().all(|&d| d == 1));
        let sites = sim.organic_detritus.len();
        assert_eq!(sim.gas_activity().flows.len(), sites);
        assert!(
            sim.gas_activity()
                .flows
                .iter()
                .all(|f| f.reaction_id == REACTION_DECOMPOSITION
                    && f.cell_id.is_none()
                    && f.amount_raw == 3
                    && f.failure.is_none())
        );
        sim.gas_activity.clear();
        sim.abiotic_decomposition_step().unwrap();
        assert_eq!(sim.gas_activity().flows.len(), sites);
        assert!(
            sim.gas_activity()
                .flows
                .iter()
                .all(|f| f.amount_raw == 0 && f.failure == Some(failure))
        );
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
        assert!(sim.audit().balanced);
        if failure == GasFailure::Oxygen {
            sim.world.fill_field(FieldChannel::Oxygen, Fx::from_raw(1));
            sim.config.abiotic.decomposition_rate_q16 = Fx::from_raw(1);
            sim.abiotic_decomposition_step().unwrap();
            assert_eq!(site(&sim), [0, 4, 4]);
            assert_eq!(sim.audit().matter_detritus_pool_raw, 0);
            assert_eq!(sim.heat_raw, sites as i64 * 4 * 48 * U_RAW / Q_RAW);
            sim.gas_activity.clear();
            sim.abiotic_decomposition_step().unwrap();
            assert!(sim.gas_activity().flows.is_empty());
            assert!(sim.audit().balanced);
        }
    }
}
